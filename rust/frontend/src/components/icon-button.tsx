import type { LucideIcon } from "lucide-react"
import { Button } from "@/components/ui/button"
import type { ComponentProps } from "react"

export function IconButton({
  icon: Icon,
  label,
  ...props
}: ComponentProps<typeof Button> & { icon: LucideIcon; label: string }) {
  return (
    <Button type="button" variant="ghost" size="icon-sm" title={label} aria-label={label} {...props}>
      <Icon aria-hidden="true" />
    </Button>
  )
}
