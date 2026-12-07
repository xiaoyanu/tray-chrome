import { Ellipsis, Search, type LucideIcon } from "lucide-react"
import { type ComponentProps, type ReactNode, useState } from "react"
import { IconButton } from "@/components/icon-button"
import { Button } from "@/components/ui/button"
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu"
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { message } from "@/lib/manager"
import { cn } from "@/lib/utils"

export type Task = () => unknown
export type Command = [label: string, task: Task]
export type Feedback = { text: string; error?: boolean }

export function useFeedback() {
  const [feedback, setFeedback] = useState<Feedback>()
  function run(task: Task) {
    void Promise.resolve().then(task).catch(error => setFeedback({ text: message(error), error: true }))
  }
  return { feedback, setFeedback, run }
}

export function Status({ feedback, id = "status" }: { feedback?: Feedback; id?: string }) {
  return (
    <div id={id} role={feedback?.error ? "alert" : "status"} className={cn(
      "min-w-0 text-xs leading-relaxed break-words text-muted-foreground empty:hidden",
      feedback?.error && "text-destructive",
    )}>{feedback?.text}</div>
  )
}

export function PanelHeading({ title, icon: Icon }: { title: string; icon: LucideIcon }) {
  return (
    <header className="flex items-center gap-3">
      <div className="grid size-9 shrink-0 place-items-center rounded-lg bg-accent text-accent-foreground">
        <Icon className="size-[18px]" strokeWidth={1.8} aria-hidden="true" />
      </div>
      <h1 id="heading" className="text-xl font-semibold tracking-tight">{title}</h1>
    </header>
  )
}

export function Toolbar({ id = "toolbar", children }: { id?: string; children: ReactNode }) {
  return <div id={id} className="flex flex-wrap items-center gap-2">{children}</div>
}

export function SearchBox({ label, value, onChange, onSearch }: {
  label: string
  value: string
  onChange: (value: string) => void
  onSearch: () => void
}) {
  return (
    <form className="flex min-w-0 flex-[1_1_225px] items-center gap-2" onSubmit={event => {
      event.preventDefault()
      onSearch()
    }}>
      <div className="relative min-w-0 flex-1">
        <Search className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden="true" />
        <Input type="search" aria-label={label} placeholder={label} value={value}
          className="pl-8" onChange={event => onChange(event.target.value)} />
      </div>
      <Button type="submit" variant="outline">搜索</Button>
    </form>
  )
}

export function Field({ id, label, children }: { id: string; label: string; children: ReactNode }) {
  return (
    <div className="grid min-w-0 gap-2">
      <Label htmlFor={id} className="leading-snug">{label}</Label>
      {children}
    </div>
  )
}

export function Empty({ children }: { children: ReactNode }) {
  return <div className="grid min-h-32 place-items-center px-4 py-8 text-center text-sm text-muted-foreground">{children}</div>
}

export function ListRows({ children, className, ...props }: ComponentProps<"div">) {
  return (
    <div id="rows" className={cn("min-w-0 overflow-hidden rounded-xl border bg-card", className)} {...props}>
      {children}
    </div>
  )
}

export function Details({ title, description }: { title: string; description?: string }) {
  return (
    <div className="min-w-0 flex-1">
      <div className="truncate font-medium">{title}</div>
      {description && <div className="mt-0.5 truncate text-xs text-muted-foreground">{description}</div>}
    </div>
  )
}

export function ActionMenu({ label, commands, run, iconOnly = false }: {
  label: string
  commands: Command[]
  run: (task: Task) => void
  iconOnly?: boolean
}) {
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        {iconOnly
          ? <IconButton icon={Ellipsis} label={label} className="text-muted-foreground" />
          : <Button type="button" variant="outline"><Ellipsis />{label}</Button>}
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-36">
        {commands.map(([name, task]) => (
          <DropdownMenuItem key={name} onSelect={() => run(task)}>{name}</DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

export function ItemRow({
  itemKey, selected, onSelect, commands, remove, run, children, className, ...props
}: ComponentProps<"div"> & {
  itemKey: string
  selected: boolean
  onSelect: () => void
  commands: Command[]
  remove?: Task
  run: (task: Task) => void
}) {
  const primary = commands[0]?.[1]
  return (
    <ContextMenu modal={false}>
      <ContextMenuTrigger asChild>
        <div {...props} data-key={itemKey} data-selected={selected} tabIndex={0} role="group"
          className={cn("flex min-h-13 min-w-0 items-center gap-2.5 border-b px-3 py-1.5 last:border-b-0 hover:bg-muted/70 focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset focus-visible:outline-none",
            selected && "bg-accent/65", className)}
          onFocus={onSelect} onClick={onSelect} onContextMenu={onSelect}
          onDoubleClick={event => {
            if (primary && !(event.target as Element).closest("button, input")) run(primary)
          }} onKeyDown={event => {
            if (event.target !== event.currentTarget) return
            const task = event.key === "Enter" ? primary : event.key === "Delete" ? remove : undefined
            if (task) {
              event.preventDefault()
              run(task)
            }
          }}>
          {children}
          {commands.length > 0 && <ActionMenu label="更多操作" iconOnly commands={commands} run={run} />}
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="min-w-36">
        {commands.map(([name, task]) => (
          <ContextMenuItem key={name} onSelect={() => run(task)}>{name}</ContextMenuItem>
        ))}
      </ContextMenuContent>
    </ContextMenu>
  )
}
