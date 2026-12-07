import {
  createContext, type FormEvent, type ReactNode, useContext, useEffect, useRef, useState,
} from "react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog"
import { message } from "@/lib/manager"

type Editor = {
  title: string
  description?: string
  content?: ReactNode
  confirm?: string
  destructive?: boolean
  saveShortcut?: boolean
  submit: (data: FormData) => unknown
}

const EditorContext = createContext<{ show: (editor: Editor) => void; open: boolean } | null>(null)

export function useEditor() {
  return useContext(EditorContext)!
}

export function EditorProvider({ children }: { children: ReactNode }) {
  const [editor, setEditor] = useState<(Editor & { id: number }) | null>(null)
  const serial = useRef(0)
  const focus = useRef<HTMLElement | null>(null)

  function show(next: Editor) {
    if (!editor) focus.current = document.activeElement as HTMLElement | null
    setEditor({ ...next, id: ++serial.current })
  }

  return (
    <EditorContext.Provider value={{ show, open: Boolean(editor) }}>
      {children}
      {editor && (
        <EditorDialog key={editor.id} editor={editor}
          close={() => {
            setEditor(current => current?.id === editor.id ? null : current)
            requestAnimationFrame(() => {
              if (!document.querySelector("[data-slot=dialog-content]")) focus.current?.focus()
            })
          }} />
      )}
    </EditorContext.Provider>
  )
}

function EditorDialog({ editor, close }: { editor: Editor; close: () => void }) {
  const form = useRef<HTMLFormElement>(null)
  const saving = useRef(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState("")

  useEffect(() => {
    if (!editor.saveShortcut) return
    const save = (event: KeyboardEvent) => {
      if (!event.ctrlKey || event.key.toLowerCase() !== "s") return
      event.preventDefault()
      form.current?.requestSubmit()
    }
    window.addEventListener("keydown", save)
    return () => window.removeEventListener("keydown", save)
  }, [editor.saveShortcut])

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (saving.current) return
    saving.current = true
    setBusy(true)
    setError("")
    const data = new FormData(event.currentTarget)
    try {
      await editor.submit(data)
      close()
    } catch (error) {
      setError(message(error))
      setBusy(false)
      saving.current = false
    }
  }

  return (
    <Dialog open onOpenChange={open => { if (!open && !saving.current) close() }}>
      <DialogContent showCloseButton={false} {...(!editor.description ? { "aria-describedby": undefined } : {})}
        className="block overflow-hidden rounded-xl p-0 sm:max-w-[576px]">
        <form id="edit" ref={form} onSubmit={submit} className="grid max-h-[calc(100dvh-24px)] min-h-0 grid-rows-[auto_minmax(0,1fr)_auto]">
          <header className="border-b px-5 py-4">
            <DialogTitle className="text-base">{editor.title}</DialogTitle>
            {editor.description && <DialogDescription className="mt-2">{editor.description}</DialogDescription>}
          </header>
          <div className="grid min-h-0 gap-3 overflow-y-auto px-5 py-4 [scrollbar-width:thin] empty:hidden" inert={busy}>
            {editor.content}
          </div>
          <footer className="flex flex-wrap items-center justify-end gap-2 border-t px-5 py-3">
            {error && <div id="dialog-error" role="alert" className="w-full text-xs text-destructive">{error}</div>}
            <Button type="button" variant="ghost" disabled={busy} onClick={close}>取消</Button>
            <Button type="submit" variant={editor.destructive ? "destructive" : "default"} disabled={busy}>{editor.confirm || "保存"}</Button>
          </footer>
        </form>
      </DialogContent>
    </Dialog>
  )
}

export function stringField(data: FormData, name: string) {
  return String(data.get(name) ?? "")
}
