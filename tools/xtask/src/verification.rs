//! Verification commands: loopback, click, and app bundling.
//!
//! Each command writes a JSON report under `target/verification/` (or the app under
//! `target/bundle/<profile>/`) and reports missing evidence as incomplete rather than passing.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::outcome::{CommandError, CommandOutcome};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Correlates externally captured loopback audio. The AUHAL wrapper has no input API.
pub(crate) fn run_loopback(
    workspace_root: &Path,
    arguments: &[String],
) -> Result<CommandOutcome, CommandError> {
    let report = workspace_root.join("target/verification/loopback.json");
    let result = match (parse_option(arguments, "--capture"), parse_option(arguments, "--stimulus")) {
        (Some(capture), Some(stimulus)) => correlate_loopback(Path::new(capture), Path::new(stimulus), arguments),
        _ => Err("--capture and --stimulus f32le evidence are mandatory; output-only AUHAL cannot capture loopback".to_owned()),
    };
    match result {
        Ok(metrics) => {
            let qualified = metrics.correlation >= 0.95;
            write_json(
                &report,
                &json!({
                    "command":"loopback", "schema_version":1,
                    "capture_api":"external_required_output_only_auhal", "qualified":qualified,
                    "certified":false, "status":if qualified {"qualified"} else {"correlation_failed"},
                    "capture_samples":metrics.capture_samples, "stimulus_samples":metrics.stimulus_samples,
                    "lag_frames":metrics.lag_frames, "correlation":metrics.correlation,
                }),
            )?;
            Ok(if qualified {
                CommandOutcome::passed()
            } else {
                CommandOutcome::acceptance_failure()
            })
        }
        Err(detail) => {
            write_json(
                &report,
                &json!({"command":"loopback", "schema_version":1, "qualified":false, "certified":false, "status":"evidence_incomplete", "detail":detail}),
            )?;
            Ok(CommandOutcome::acceptance_failure())
        }
    }
}

/// Measures discontinuities in captured fault-transition audio.
pub(crate) fn run_click_test(
    workspace_root: &Path,
    arguments: &[String],
) -> Result<CommandOutcome, CommandError> {
    let fault = parse_option(arguments, "--fault").unwrap_or("unspecified");
    let threshold = parse_f64_option(arguments, "--max-derivative", 0.1)?;
    let report = workspace_root.join("target/verification/click-test.json");
    let Some(capture) = parse_option(arguments, "--capture") else {
        write_json(
            &report,
            &json!({"command":"click-test", "schema_version":1, "qualified":false, "certified":false, "status":"evidence_incomplete", "detail":"--capture f32le audio is mandatory; synthetic fault containment is not click evidence"}),
        )?;
        return Ok(CommandOutcome::acceptance_failure());
    };
    let samples = read_f32le(Path::new(capture))?;
    let Some((max_derivative, rms_derivative)) = derivative_metrics(&samples) else {
        return Err(CommandError::InvalidConfiguration(
            "captured audio must contain at least two finite f32 samples".to_owned(),
        ));
    };
    let qualified = max_derivative <= threshold;
    write_json(
        &report,
        &json!({"command":"click-test", "schema_version":1, "fault":fault, "capture":capture, "samples":samples.len(), "max_derivative":max_derivative, "rms_derivative":rms_derivative, "threshold":threshold, "qualified":qualified, "certified":false, "status":if qualified {"qualified"} else {"click_threshold_exceeded"}}),
    )?;
    Ok(if qualified {
        CommandOutcome::passed()
    } else {
        CommandOutcome::acceptance_failure()
    })
}

/// Builds either an explicitly non-distributable local development app or a fully signed
/// release candidate. Resource and brand-policy inputs are declarative under `packaging/resources`.
#[allow(clippy::too_many_lines)]
pub(crate) fn run_bundle(
    workspace_root: &Path,
    arguments: &[String],
) -> Result<CommandOutcome, CommandError> {
    let profile = parse_option(arguments, "--profile").unwrap_or("local-dev");
    if !matches!(profile, "local-dev" | "release") {
        return Err(CommandError::InvalidConfiguration(
            "--profile must be `local-dev` or `release`".to_owned(),
        ));
    }
    let release = profile == "release";
    let manifest_path = workspace_root.join(format!("packaging/resources/{profile}.json"));
    let manifest = read_resource_manifest(&manifest_path)?;
    if manifest.schema_version != 1 || manifest.profile != profile {
        return Err(CommandError::InvalidConfiguration(format!(
            "{} must declare schema_version 1 and profile `{profile}`",
            manifest_path.display()
        )));
    }

    let artifact_root = workspace_root.join("target/bundle").join(profile);
    let checklist = artifact_root.join("bundle-checklist.json");
    if release {
        let blockers = release_blockers(&manifest, workspace_root);
        if !blockers.is_empty() {
            write_json(
                &checklist,
                &json!({
                    "command": "bundle", "profile": profile,
                    "status": "release_blocked", "release_blockers": blockers,
                    "resource_manifest": manifest_path,
                }),
            )?;
            println!("BUNDLE: release blocked; artifacts={}", checklist.display());
            return Ok(CommandOutcome::acceptance_failure());
        }
    }

    let build_number = parse_build_number(arguments, release)?;
    let version = workspace_version(workspace_root)?;
    let cargo_profile = if release { "release" } else { "debug" };
    let mut build_args = vec!["build".to_owned()];
    if release {
        build_args.push("--release".to_owned());
    }
    for package in ["superposition", "sp-plugin-worker", "sp-plugin-scanner"] {
        build_args.extend(["-p".to_owned(), package.to_owned()]);
    }
    let status = Command::new("cargo")
        .args(&build_args)
        .current_dir(workspace_root)
        .status()
        .map_err(|error| CommandError::Infrastructure(format!("cargo build failed: {error}")))?;
    if !status.success() {
        return Err(CommandError::Infrastructure(
            "cargo build for bundle failed".to_owned(),
        ));
    }

    let target_dir = workspace_root.join("target").join(cargo_profile);
    let app_root = artifact_root.join("Superposition.app");
    if app_root.exists() {
        fs::remove_dir_all(&app_root).map_err(|error| {
            CommandError::Infrastructure(format!("could not reset {}: {error}", app_root.display()))
        })?;
    }
    let contents = app_root.join("Contents");
    let macos = contents.join("MacOS");
    let helpers = contents.join("Helpers");
    let resources = contents.join("Resources");
    for directory in [&macos, &helpers, &resources] {
        fs::create_dir_all(directory).map_err(|error| {
            CommandError::Infrastructure(format!("could not create app layout: {error}"))
        })?;
    }

    let plist_template = workspace_root.join("packaging/macos/Info.plist");
    let plist = fs::read_to_string(&plist_template).map_err(|error| {
        CommandError::Infrastructure(format!(
            "could not read {}: {error}",
            plist_template.display()
        ))
    })?;
    if !plist.contains("__VERSION__") || !plist.contains("__BUILD__") {
        return Err(CommandError::InvalidConfiguration(format!(
            "{} must contain __VERSION__ and __BUILD__ placeholders",
            plist_template.display()
        )));
    }
    fs::write(
        contents.join("Info.plist"),
        plist
            .replace("__VERSION__", &version)
            .replace("__BUILD__", &build_number),
    )
    .map_err(|error| {
        CommandError::Infrastructure(format!("could not write Info.plist: {error}"))
    })?;

    copy_binary(
        &target_dir.join("superposition"),
        &macos.join("superposition"),
    )?;
    copy_binary(
        &target_dir.join("sp-plugin-worker"),
        &helpers.join("sp-plugin-worker"),
    )?;
    copy_binary(
        &target_dir.join("sp-plugin-scanner"),
        &helpers.join("sp-plugin-scanner"),
    )?;
    let staged_resources = stage_resources(workspace_root, &resources, &manifest.resources)?;

    let app_entitlements = workspace_root.join("packaging/entitlements/app.entitlements");
    let helper_entitlements = workspace_root.join("packaging/entitlements/helper.entitlements");
    validate_entitlement_templates(&app_entitlements, &helper_entitlements)?;

    let binary_paths = [
        ("app", macos.join("superposition")),
        ("sp-plugin-worker", helpers.join("sp-plugin-worker")),
        ("sp-plugin-scanner", helpers.join("sp-plugin-scanner")),
    ];
    let helper_manifest = helper_manifest(&binary_paths, workspace_root)?;
    let helper_manifest_path = resources.join("superposition-helper-manifest.json");
    write_json(&helper_manifest_path, &helper_manifest)?;
    let provenance = build_provenance(workspace_root, &version, &build_number, profile);
    write_json(
        &resources.join("superposition-build-provenance.json"),
        &provenance,
    )?;

    let mut signing = json!({ "mode": "unsigned-local-development" });
    if release {
        let identity = required_option(arguments, "--identity")?;
        let notary_profile = required_option(arguments, "--notary-profile")?;
        sign_release_bundle(
            &app_root,
            &binary_paths,
            &app_entitlements,
            &helper_entitlements,
            identity,
        )?;
        verify_signed_entitlements(&binary_paths)?;
        verify_codesign(&app_root)?;
        notarize_staple_and_assess(&app_root, &artifact_root, notary_profile)?;
        verify_codesign(&app_root)?;
        signing = json!({
            "mode": "developer-id", "identity": identity, "hardened_runtime": true,
            "notary_keychain_profile": notary_profile, "notarized": true,
            "stapled": true, "spctl_assessed": true,
        });
    } else if arguments.iter().any(|argument| argument == "--sign") {
        sign_local_bundle(
            &app_root,
            &binary_paths,
            &app_entitlements,
            &helper_entitlements,
        )?;
        verify_signed_entitlements(&binary_paths)?;
        verify_codesign(&app_root)?;
        signing = json!({ "mode": "ad-hoc-local-development", "hardened_runtime": false });
    }

    write_json(
        &checklist,
        &json!({
            "command": "bundle", "profile": profile,
            "status": if release { "release_ready" } else { "local_development_bundle_assembled" },
            "app_bundle": app_root, "resource_manifest": manifest_path,
            "staged_resources": staged_resources, "helper_protocol_manifest": helper_manifest_path,
            "build_provenance": provenance, "signing": signing,
            "release_distribution": release,
        }),
    )?;
    println!(
        "BUNDLE: profile={profile}, artifacts={}",
        checklist.display()
    );
    Ok(CommandOutcome::passed())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceManifest {
    schema_version: u32,
    profile: String,
    release_approvals: ReleaseApprovals,
    resources: Vec<ResourceEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseApprovals {
    logo: Approval,
    icon: Approval,
    fonts: Approval,
    fault_red: FaultRedApproval,
    provenance: Approval,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_field_names,
    reason = "field names mirror the approved qualification file keys"
)]
struct Approval {
    approved: bool,
    approval_owner: Option<String>,
    approval_reference: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_field_names,
    reason = "field names mirror the approved qualification file keys"
)]
struct FaultRedApproval {
    approved: bool,
    value: Option<String>,
    approval_owner: Option<String>,
    approval_reference: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceEntry {
    source: String,
    destination: String,
    sha256: Option<String>,
    provenance: ResourceProvenance,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceProvenance {
    source: Option<String>,
    license: Option<String>,
    rights_holder: Option<String>,
    approval_owner: Option<String>,
    approval_reference: Option<String>,
}

fn read_resource_manifest(path: &Path) -> Result<ResourceManifest, CommandError> {
    let bytes = fs::read(path).map_err(|error| {
        CommandError::Infrastructure(format!(
            "could not read resource manifest {}: {error}",
            path.display()
        ))
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        CommandError::InvalidConfiguration(format!(
            "invalid resource manifest {}: {error}",
            path.display()
        ))
    })
}

fn release_blockers(manifest: &ResourceManifest, workspace_root: &Path) -> Vec<String> {
    let mut blockers = Vec::new();
    for (name, approval) in [
        ("approved production logo", &manifest.release_approvals.logo),
        ("approved production icon", &manifest.release_approvals.icon),
        (
            "licensed production fonts",
            &manifest.release_approvals.fonts,
        ),
        (
            "documented asset provenance",
            &manifest.release_approvals.provenance,
        ),
    ] {
        if !approval.approved
            || approval.approval_owner.as_deref().unwrap_or("").is_empty()
            || approval
                .approval_reference
                .as_deref()
                .unwrap_or("")
                .is_empty()
        {
            blockers.push(format!("{name} approval is incomplete"));
        }
    }
    let fault_red = &manifest.release_approvals.fault_red;
    if !fault_red.approved
        || fault_red.value.as_deref().unwrap_or("").is_empty()
        || fault_red.approval_owner.as_deref().unwrap_or("").is_empty()
        || fault_red
            .approval_reference
            .as_deref()
            .unwrap_or("")
            .is_empty()
    {
        blockers.push("approved fault-red token is incomplete".to_owned());
    }
    for resource in &manifest.resources {
        if resource
            .sha256
            .as_deref()
            .as_ref()
            .is_none_or(|hash| !is_sha256(hash))
        {
            blockers.push(format!("{} lacks a valid SHA-256", resource.source));
        }
        if [
            resource.provenance.source.as_deref(),
            resource.provenance.license.as_deref(),
            resource.provenance.rights_holder.as_deref(),
            resource.provenance.approval_owner.as_deref(),
            resource.provenance.approval_reference.as_deref(),
        ]
        .iter()
        .any(|field| field.is_none_or(str::is_empty))
        {
            blockers.push(format!("{} lacks complete provenance", resource.source));
        }
        if !workspace_root.join(&resource.source).is_file() {
            blockers.push(format!("required resource is missing: {}", resource.source));
        }
    }
    blockers
}

fn stage_resources(
    workspace_root: &Path,
    destination_root: &Path,
    resources: &[ResourceEntry],
) -> Result<Vec<Value>, CommandError> {
    let mut staged = Vec::new();
    for resource in resources {
        let source_relative = safe_relative_path(&resource.source, "resource source")?;
        let destination_relative =
            safe_relative_path(&resource.destination, "resource destination")?;
        let source = workspace_root.join(source_relative);
        let destination = destination_root.join(destination_relative);
        let expected = resource.sha256.as_deref().ok_or_else(|| {
            CommandError::InvalidConfiguration(format!("{} is missing sha256", source.display()))
        })?;
        if !is_sha256(expected) {
            return Err(CommandError::InvalidConfiguration(format!(
                "{} has invalid sha256",
                source.display()
            )));
        }
        let actual = sha256_file(&source)?;
        if actual != expected {
            return Err(CommandError::InvalidConfiguration(format!(
                "SHA-256 mismatch for {}",
                source.display()
            )));
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                CommandError::Infrastructure(format!(
                    "could not create resource directory: {error}"
                ))
            })?;
        }
        fs::copy(&source, &destination).map_err(|error| {
            CommandError::Infrastructure(format!("could not stage {}: {error}", source.display()))
        })?;
        staged.push(json!({"source": resource.source, "destination": resource.destination, "sha256": actual}));
    }
    Ok(staged)
}

fn safe_relative_path<'a>(value: &'a str, field: &str) -> Result<&'a Path, CommandError> {
    let path = Path::new(value);
    if value.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(CommandError::InvalidConfiguration(format!(
            "{field} must be a non-empty relative path"
        )));
    }
    Ok(path)
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sha256_file(path: &Path) -> Result<String, CommandError> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = fs::read(path).map_err(|error| {
        CommandError::Infrastructure(format!("could not read {}: {error}", path.display()))
    })?;
    let digest = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    Ok(encoded)
}

fn validate_entitlement_templates(app: &Path, helper: &Path) -> Result<(), CommandError> {
    let app_body = fs::read_to_string(app).map_err(|error| {
        CommandError::Infrastructure(format!("could not read {}: {error}", app.display()))
    })?;
    let helper_body = fs::read_to_string(helper).map_err(|error| {
        CommandError::Infrastructure(format!("could not read {}: {error}", helper.display()))
    })?;
    if !has_library_validation_value(&app_body, false) {
        return Err(CommandError::InvalidConfiguration(
            "app entitlement must explicitly keep library validation enabled".to_owned(),
        ));
    }
    if !has_library_validation_value(&helper_body, true) {
        return Err(CommandError::InvalidConfiguration(
            "helper entitlement must explicitly disable library validation".to_owned(),
        ));
    }
    Ok(())
}

fn has_library_validation_value(entitlements: &str, expected: bool) -> bool {
    let key = "<key>com.apple.security.cs.disable-library-validation</key>";
    let Some(value) = entitlements.split_once(key).map(|(_, value)| value) else {
        return false;
    };
    value
        .trim_start()
        .starts_with(if expected { "<true/>" } else { "<false/>" })
}

fn sign_release_bundle(
    app_root: &Path,
    binaries: &[(&str, PathBuf)],
    app_entitlements: &Path,
    helper_entitlements: &Path,
    identity: &str,
) -> Result<(), CommandError> {
    for (_, helper) in &binaries[1..] {
        run_codesign(helper, helper_entitlements, identity, true)?;
    }
    run_codesign(app_root, app_entitlements, identity, true)
}

fn sign_local_bundle(
    app_root: &Path,
    binaries: &[(&str, PathBuf)],
    app_entitlements: &Path,
    helper_entitlements: &Path,
) -> Result<(), CommandError> {
    for (_, helper) in &binaries[1..] {
        run_codesign(helper, helper_entitlements, "-", false)?;
    }
    run_codesign(app_root, app_entitlements, "-", false)
}

fn run_codesign(
    path: &Path,
    entitlements: &Path,
    identity: &str,
    hardened_runtime: bool,
) -> Result<(), CommandError> {
    let mut command = Command::new("codesign");
    command
        .args(["--force", "--sign", identity, "--entitlements"])
        .arg(entitlements);
    if hardened_runtime {
        command.args(["--options", "runtime", "--timestamp"]);
    }
    let status = command.arg(path).status().map_err(|error| {
        CommandError::Infrastructure(format!("could not codesign {}: {error}", path.display()))
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(CommandError::Infrastructure(format!(
            "codesign failed for {}",
            path.display()
        )))
    }
}

fn verify_signed_entitlements(binaries: &[(&str, PathBuf)]) -> Result<(), CommandError> {
    for (name, binary) in binaries {
        let output = Command::new("codesign")
            .args(["-d", "--entitlements", ":-"])
            .arg(binary)
            .output()
            .map_err(|error| {
                CommandError::Infrastructure(format!(
                    "could not inspect signed entitlements for {name}: {error}"
                ))
            })?;
        let output_text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = *name != "app";
        if !output.status.success() || !has_library_validation_value(&output_text, expected) {
            return Err(CommandError::Infrastructure(format!(
                "signed entitlement verification failed for {name}"
            )));
        }
    }
    Ok(())
}

fn verify_codesign(app_root: &Path) -> Result<(), CommandError> {
    run_checked(
        Command::new("codesign")
            .args(["--verify", "--deep", "--strict", "--verbose=4"])
            .arg(app_root),
        "codesign deep/strict verification",
    )
}

fn notarize_staple_and_assess(
    app_root: &Path,
    artifact_root: &Path,
    profile: &str,
) -> Result<(), CommandError> {
    let archive = artifact_root.join("Superposition-notarization.zip");
    run_checked(
        Command::new("ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(app_root)
            .arg(&archive),
        "notarization archive creation",
    )?;
    run_checked(
        Command::new("xcrun")
            .args(["notarytool", "submit"])
            .arg(&archive)
            .args(["--keychain-profile", profile, "--wait"]),
        "notarytool submission",
    )?;
    run_checked(
        Command::new("xcrun")
            .args(["stapler", "staple"])
            .arg(app_root),
        "notary ticket stapling",
    )?;
    run_checked(
        Command::new("xcrun")
            .args(["stapler", "validate"])
            .arg(app_root),
        "staple validation",
    )?;
    run_checked(
        Command::new("spctl")
            .args(["--assess", "--type", "execute", "--verbose=4"])
            .arg(app_root),
        "spctl assessment",
    )
}

fn run_checked(command: &mut Command, operation: &str) -> Result<(), CommandError> {
    let status = command.status().map_err(|error| {
        CommandError::Infrastructure(format!("could not run {operation}: {error}"))
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(CommandError::Infrastructure(format!("{operation} failed")))
    }
}

fn required_option<'a>(arguments: &'a [String], name: &str) -> Result<&'a str, CommandError> {
    parse_option(arguments, name)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            CommandError::InvalidConfiguration(format!("{name} is required for a release bundle"))
        })
}

fn parse_build_number(arguments: &[String], release: bool) -> Result<String, CommandError> {
    let build = parse_option(arguments, "--build-number").unwrap_or(if release { "" } else { "0" });
    if build.is_empty()
        || !build
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(CommandError::InvalidConfiguration(
            "--build-number must be a dot-separated numeric CFBundleVersion".to_owned(),
        ));
    }
    Ok(build.to_owned())
}

fn workspace_version(workspace_root: &Path) -> Result<String, CommandError> {
    let manifest = fs::read_to_string(workspace_root.join("Cargo.toml")).map_err(|error| {
        CommandError::Infrastructure(format!("could not read workspace Cargo.toml: {error}"))
    })?;
    manifest
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("version = ")
                .map(|value| value.trim().trim_matches('"').to_owned())
        })
        .filter(|version| !version.is_empty())
        .ok_or_else(|| {
            CommandError::InvalidConfiguration("workspace package version is missing".to_owned())
        })
}

fn helper_manifest(
    binaries: &[(&str, PathBuf)],
    workspace_root: &Path,
) -> Result<Value, CommandError> {
    let helpers = binaries
        .iter()
        .map(|(name, path)| Ok(json!({"name": name, "sha256": sha256_file(path)?})))
        .collect::<Result<Vec<_>, CommandError>>()?;
    Ok(
        json!({"schema_version": 1, "protocol": protocol_versions(workspace_root)?, "helpers": helpers}),
    )
}

fn protocol_versions(workspace_root: &Path) -> Result<Value, CommandError> {
    let protocol = fs::read_to_string(workspace_root.join("crates/sp-protocol/src/lib.rs"))
        .map_err(|error| {
            CommandError::Infrastructure(format!("could not read protocol version: {error}"))
        })?;
    let control = fs::read_to_string(workspace_root.join("crates/sp-protocol/src/control.rs"))
        .map_err(|error| {
            CommandError::Infrastructure(format!(
                "could not read control protocol version: {error}"
            ))
        })?;
    Ok(json!({
        "shared_memory": const_value(&protocol, "PROTOCOL_VERSION")?,
        "control": const_value(&control, "CONTROL_PROTOCOL_VERSION")?,
    }))
}

fn const_value(source: &str, name: &str) -> Result<u64, CommandError> {
    source
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix(&format!("pub const {name}: "))
                .and_then(|value| {
                    value
                        .rsplit_once('=')
                        .map(|(_, value)| value.trim().trim_end_matches(';').parse::<u64>().ok())
                })
                .flatten()
        })
        .ok_or_else(|| CommandError::InvalidConfiguration(format!("could not parse {name}")))
}

fn build_provenance(workspace_root: &Path, version: &str, build: &str, profile: &str) -> Value {
    json!({
        "schema_version": 1, "version": version, "build_number": build, "profile": profile,
        "git_commit": command_output(workspace_root, "git", &["rev-parse", "HEAD"]),
        "git_dirty": command_output(workspace_root, "git", &["status", "--porcelain"]),
        "rustc": command_output(workspace_root, "rustc", &["-Vv"]),
        "xcode": command_output(workspace_root, "xcodebuild", &["-version"]),
    })
}

fn command_output(workspace_root: &Path, program: &str, arguments: &[&str]) -> Value {
    match Command::new(program)
        .args(arguments)
        .current_dir(workspace_root)
        .output()
    {
        Ok(output) if output.status.success() => {
            Value::String(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        }
        Ok(output) => Value::String(format!(
            "unavailable: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(error) => Value::String(format!("unavailable: {error}")),
    }
}

fn copy_binary(source: &Path, destination: &Path) -> Result<(), CommandError> {
    fs::copy(source, destination).map_err(|error| {
        CommandError::Infrastructure(format!(
            "could not copy {} -> {}: {error}",
            source.display(),
            destination.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(destination)
            .map_err(|error| {
                CommandError::Infrastructure(format!(
                    "could not stat {}: {error}",
                    destination.display()
                ))
            })?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(destination, permissions).map_err(|error| {
            CommandError::Infrastructure(format!(
                "could not chmod {}: {error}",
                destination.display()
            ))
        })?;
    }
    Ok(())
}

pub(crate) fn usage_loopback() -> &'static str {
    "loopback --capture <f32le> --stimulus <f32le> [--max-lag-frames <n>]"
}

pub(crate) fn usage_click_test() -> &'static str {
    "click-test --capture <f32le> [--fault <name>] [--max-derivative <value>]"
}

pub(crate) fn usage_bundle() -> &'static str {
    "bundle [--profile local-dev] [--sign] | bundle --profile release --build-number <n> --identity <Developer ID identity> --notary-profile <keychain profile>"
}

fn parse_option<'a>(arguments: &'a [String], name: &str) -> Option<&'a str> {
    arguments
        .windows(2)
        .find_map(|window| (window[0] == name).then_some(window[1].as_str()))
}

fn parse_f64_option(arguments: &[String], name: &str, default: f64) -> Result<f64, CommandError> {
    let value = parse_option(arguments, name)
        .map_or(Ok(default), str::parse::<f64>)
        .map_err(|_| {
            CommandError::InvalidConfiguration(format!(
                "{name} must be a finite non-negative number"
            ))
        })?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(CommandError::InvalidConfiguration(format!(
            "{name} must be a finite non-negative number"
        )))
    }
}

fn parse_u64_option(arguments: &[String], name: &str, default: u64) -> Result<u64, CommandError> {
    parse_option(arguments, name)
        .map_or(Ok(default), str::parse)
        .map_err(|_| {
            CommandError::InvalidConfiguration(format!("{name} must be an unsigned integer"))
        })
}

fn read_f32le(path: &Path) -> Result<Vec<f32>, CommandError> {
    let bytes = fs::read(path).map_err(|error| {
        CommandError::Infrastructure(format!("could not read {}: {error}", path.display()))
    })?;
    if bytes.len() % 4 != 0 {
        return Err(CommandError::InvalidConfiguration(format!(
            "{} is not f32le audio",
            path.display()
        )));
    }
    let samples: Vec<f32> = bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect();
    if samples.iter().any(|sample| !sample.is_finite()) {
        return Err(CommandError::InvalidConfiguration(format!(
            "{} contains non-finite samples",
            path.display()
        )));
    }
    Ok(samples)
}

struct LoopbackMetrics {
    capture_samples: usize,
    stimulus_samples: usize,
    lag_frames: usize,
    correlation: f64,
}

fn correlate_loopback(
    capture_path: &Path,
    stimulus_path: &Path,
    arguments: &[String],
) -> Result<LoopbackMetrics, String> {
    let capture = read_f32le(capture_path).map_err(|error| error.to_string())?;
    let stimulus = read_f32le(stimulus_path).map_err(|error| error.to_string())?;
    if stimulus.is_empty() || stimulus.len() > 4096 || stimulus.len() > capture.len() {
        return Err("stimulus must contain 1..=4096 samples and fit within capture".to_owned());
    }
    let max_lag = usize::try_from(
        parse_u64_option(arguments, "--max-lag-frames", 96_000)
            .map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let mut best = (-1.0_f64, 0_usize);
    for lag in 0..=max_lag.min(capture.len() - stimulus.len()) {
        let (mut dot, mut captured_energy, mut stimulus_energy) = (0.0, 0.0, 0.0);
        for (captured, emitted) in capture[lag..lag + stimulus.len()].iter().zip(&stimulus) {
            let captured = f64::from(*captured);
            let emitted = f64::from(*emitted);
            dot += captured * emitted;
            captured_energy += captured * captured;
            stimulus_energy += emitted * emitted;
        }
        if captured_energy > 0.0 && stimulus_energy > 0.0 {
            let correlation = dot / (captured_energy * stimulus_energy).sqrt();
            if correlation > best.0 {
                best = (correlation, lag);
            }
        }
    }
    if best.0 < 0.0 {
        return Err("capture or stimulus has zero energy".to_owned());
    }
    Ok(LoopbackMetrics {
        capture_samples: capture.len(),
        stimulus_samples: stimulus.len(),
        lag_frames: best.1,
        correlation: best.0,
    })
}

#[allow(
    clippy::cast_precision_loss,
    reason = "sample counts stay far below f64 precision limits"
)]
fn derivative_metrics(samples: &[f32]) -> Option<(f64, f64)> {
    if samples.len() < 2 {
        return None;
    }
    let mut max = 0.0_f64;
    let mut squares = 0.0_f64;
    for pair in samples.windows(2) {
        let derivative = f64::from(pair[1] - pair[0]).abs();
        max = max.max(derivative);
        squares += derivative * derivative;
    }
    Some((max, (squares / (samples.len() - 1) as f64).sqrt()))
}

fn write_json(path: &Path, value: &Value) -> Result<(), CommandError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            CommandError::Infrastructure(format!("could not create {}: {error}", parent.display()))
        })?;
    }
    let body = serde_json::to_vec_pretty(value)
        .map_err(|error| CommandError::Infrastructure(format!("could not encode JSON: {error}")))?;
    fs::write(path, body).map_err(|error| {
        CommandError::Infrastructure(format!("could not write {}: {error}", path.display()))
    })
}
