import type { ComponentProps } from "react"
import { OTPInput, REGEXP_ONLY_DIGITS } from "input-otp"
import { cn } from "@/lib/utils"

type Props = Omit<ComponentProps<typeof OTPInput>, "type" | "maxLength" | "pattern" | "render" | "children"> & {
  variant?: "slots" | "dots"
}

export function InputOTP({ variant = "slots", containerClassName, ...props }: Props) {
  return (
    <OTPInput {...props} data-slot="input-otp" type="password" maxLength={4}
      pattern={REGEXP_ONLY_DIGITS} inputMode="numeric" autoComplete="off"
      pushPasswordManagerStrategy="none"
      containerClassName={cn("flex w-fit items-center gap-1.5 has-disabled:opacity-60", containerClassName)}
      render={({ slots }) => slots.map(({ char, isActive }, index) => (
        <span key={index} aria-hidden="true" data-filled={char ? "" : undefined} data-active={isActive ? "" : undefined}
          className={cn(
            "grid place-items-center border border-input data-active:border-ring data-active:ring-2 data-active:ring-ring/50",
            variant === "dots"
              ? "privacy-dot rounded-full border-muted-foreground data-filled:bg-foreground"
              : "size-9 rounded-md bg-background text-base shadow-xs dark:bg-input/30",
          )}>
          {variant === "slots" && char && "•"}
        </span>
      ))} />
  )
}
