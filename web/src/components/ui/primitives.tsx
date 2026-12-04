import * as React from "react";
import { Button as UiButton } from "@ui-sdk/react/button";
import { Toggle as UiToggle } from "@ui-sdk/react/toggle";
import {
  SegmentedControl as UiSegmentedControl,
  SegmentedControlItem as UiSegmentedControlItem,
} from "@ui-sdk/react/segmented-control";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const buttonVariants = cva(
  "inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-[6px] font-medium select-none cursor-pointer border rack-keycap disabled:opacity-40 disabled:cursor-default focus-visible:outline-2 focus-visible:outline-accent",
  {
    variants: {
      variant: {
        default: "bg-hover-fill border-hairline text-ink hover:border-ink-faint",
        primary: "bg-accent border-accent text-accent-ink font-semibold hover:brightness-110",
        outline: "bg-surface border-hairline text-ink hover:bg-hover-fill",
        ghost: "bg-transparent border-transparent text-ink-dim hover:bg-hover-fill hover:text-ink",
        warn: "bg-warn-tint border-warn text-warn font-semibold",
        info: "bg-info-tint border-info text-info font-semibold",
        fault: "bg-fault-tint border-fault text-fault font-semibold",
      },
      size: {
        sm: "h-[28px] px-2 text-[12px]",
        md: "h-[30px] px-2.5 text-[12px]",
        lg: "h-[34px] px-3 text-[13px]",
        icon: "h-[30px] w-[30px] p-0",
      },
    },
    defaultVariants: {
      variant: "outline",
      size: "md",
    },
  }
);

export interface ButtonProps
  extends React.ComponentProps<typeof UiButton>,
    VariantProps<typeof buttonVariants> {}

export function Button({ className, variant, size, ...props }: ButtonProps) {
  return <UiButton className={cn(buttonVariants({ variant, size }), className)} {...props} />;
}

export function Toggle({
  tone = "warn",
  className,
  ...props
}: React.ComponentProps<typeof UiToggle> & { tone?: "warn" | "info" | "accent" }) {
  const toneClass =
    tone === "warn"
      ? "data-pressed:bg-warn-tint data-pressed:border-warn data-pressed:text-warn data-pressed:font-semibold"
      : tone === "info"
        ? "data-pressed:bg-info-tint data-pressed:border-info data-pressed:text-info data-pressed:font-semibold"
        : "data-pressed:bg-accent data-pressed:border-accent data-pressed:text-accent-ink data-pressed:font-semibold";
  return (
    <UiToggle
      className={cn(
        "inline-flex items-center justify-center h-[32px] px-2 rounded-[6px] border border-hairline bg-base text-[12px] font-medium text-ink-dim hover:bg-hover-fill hover:text-ink cursor-pointer rack-keycap",
        toneClass,
        className
      )}
      {...props}
    />
  );
}

export function SegmentedControl({
  className,
  ...props
}: React.ComponentProps<typeof UiSegmentedControl>) {
  return (
    <UiSegmentedControl
      className={cn(
        "inline-flex items-center rounded-[6px] bg-base p-0.5 border border-hairline",
        className
      )}
      {...props}
    />
  );
}

export function SegmentedControlItem({
  className,
  ...props
}: React.ComponentProps<typeof UiSegmentedControlItem>) {
  return (
    <UiSegmentedControlItem
      className={cn(
        "inline-flex items-center justify-center h-[26px] px-2.5 rounded-[4px] text-[12px] font-medium text-ink-dim cursor-pointer hover:bg-hover-fill hover:text-ink data-checked:bg-accent data-checked:text-accent-ink data-checked:font-semibold",
        className
      )}
      {...props}
    />
  );
}

export type SlotStateTone =
  | "ready"
  | "loading"
  | "recovering"
  | "bypassed"
  | "not-loaded"
  | "missing"
  | "failed"
  | "editor-open";

export function StateDot({ state, label }: { state: SlotStateTone; label?: string }) {
  const dotColor =
    state === "ready"
      ? "bg-success"
      : state === "loading" || state === "recovering"
        ? "bg-warn"
        : state === "editor-open"
          ? "bg-info"
          : state === "missing" || state === "failed"
            ? "bg-fault"
            : "bg-ink-faint";
  const textColor =
    state === "missing" || state === "failed"
      ? "text-fault"
      : state === "editor-open"
        ? "text-info"
        : state === "loading" || state === "recovering"
          ? "text-warn"
          : state === "bypassed" || state === "not-loaded"
            ? "text-ink-dim"
            : "text-ink";
  const defaultLabel =
    state === "ready"
      ? "Ready"
      : state === "loading"
        ? "Loading"
        : state === "recovering"
          ? "Recovering"
          : state === "bypassed"
            ? "Bypassed"
            : state === "not-loaded"
              ? "Not loaded"
              : state === "missing"
                ? "Missing"
                : state === "failed"
                  ? "Failed"
                  : "Editor open";
  return (
    <span className={cn("inline-flex items-center gap-1 text-[11px] leading-none whitespace-nowrap", textColor)}>
      <span className={cn("w-1.5 h-1.5 rounded-full shrink-0", dotColor)} aria-hidden="true" />
      <span>{label ?? defaultLabel}</span>
    </span>
  );
}
