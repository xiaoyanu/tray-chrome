import { FileCode2, FolderOpen, Link2, Plus, RefreshCw } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Textarea } from "@/components/ui/textarea"
import { request, useManagerEvent } from "@/lib/manager"
import { Details, Empty, Field, ItemRow, ListRows, Status, Toolbar, useFeedback } from "./common"
import { stringField, useEditor } from "./editor"

type ScriptItem = { id: string; name: string; enabled: boolean; version: string; description: string }
type Preview = ScriptItem & { source: string; text: string; matches: string[]; includes: string[]; grants: string[] }

export function Scripts() {
  const { show } = useEditor()
  const { run, feedback, setFeedback } = useFeedback()
  const [items, setItems] = useState<ScriptItem[]>([])
  const [selected, select] = useState("")
  const [pending, setPending] = useState(new Set<string>())
  const serial = useRef(0)

  async function reload() {
    const ticket = ++serial.current
    const scripts = await request<ScriptItem[]>("list")
    if (ticket === serial.current) setItems(scripts)
  }

  useEffect(() => { run(reload) }, [])
  useManagerEvent(event => {
    if (event.event === "script_install") run(() => preview(event.url))
  })

  async function persist(args: Record<string, unknown>) {
    const result = await request<{ warnings?: string[] }>("save", args)
    await reload()
    setFeedback({ text: (result.warnings || []).join("；") || "脚本已保存，刷新网页后生效" })
  }

  async function preview(url: string) {
    const script = await request<Preview>("preview", { url })
    setFeedback(undefined)
    show({
      title: "确认安装用户脚本", confirm: "安装",
      content: <dl className="grid gap-3 text-sm break-words">
        <div>
          <dt className="font-semibold">{script.name}</dt>
          {script.description && <dd className="mt-1 text-muted-foreground">{script.description}</dd>}
        </div>
        <div><dt className="text-xs text-muted-foreground">匹配范围</dt><dd>{[...script.matches, ...script.includes].join("、") || "所有网站"}</dd></div>
        <div><dt className="text-xs text-muted-foreground">权限</dt><dd>{script.grants.join("、") || "无"}</dd></div>
        {script.source && <div><dt className="text-xs text-muted-foreground">来源</dt><dd>{script.source}</dd></div>}
      </dl>,
      submit: () => persist({ text: script.text, source: script.source }),
    })
  }

  function install() {
    show({
      title: "从 URL 安装", confirm: "查看脚本",
      content: <Field id="script-url" label="脚本 URL">
        <Input id="script-url" name="url" type="url" placeholder="https://example.com/script.user.js" required />
      </Field>,
      submit: data => preview(stringField(data, "url").trim()),
    })
  }

  async function edit(item?: ScriptItem) {
    const record = await request<{ text: string }>(item ? "get" : "template", { id: item?.id })
    show({
      title: item ? "编辑脚本" : "新建脚本", saveShortcut: true,
      content: <Field id="script-code" label="用户脚本（Ctrl+S）">
        <Textarea id="script-code" name="code" spellCheck={false} defaultValue={record.text}
          className="h-[min(48dvh,360px)] min-h-32 resize-none font-mono text-xs dark:bg-background"
          onKeyDown={event => {
            if (event.key !== "Tab" || event.shiftKey) return
            event.preventDefault()
            const input = event.currentTarget
            input.setRangeText("    ", input.selectionStart, input.selectionEnd, "end")
          }} />
      </Field>,
      submit: data => persist({ id: item?.id, text: stringField(data, "code") }),
    })
  }

  async function toggle(item: ScriptItem, enabled: boolean) {
    setPending(current => new Set(current).add(item.id))
    try {
      await request("toggle", { id: item.id, enabled })
      await reload()
      setFeedback({ text: "刷新网页后生效" })
    } finally {
      setPending(current => {
        const next = new Set(current)
        next.delete(item.id)
        return next
      })
    }
  }

  return (
    <div className="grid gap-3">
      <Toolbar>
        <Button type="button" onClick={() => run(() => edit())}><Plus />新建</Button>
        <Button type="button" variant="outline" onClick={install}><Link2 />从 URL 安装</Button>
        <Button type="button" variant="outline" onClick={() => run(() => request("open_folder"))}><FolderOpen />打开文件夹</Button>
        <Button type="button" variant="ghost" onClick={() => run(reload)}><RefreshCw />刷新</Button>
      </Toolbar>
      <ListRows>
        {items.map(item => {
          const remove = () => request("delete", { id: item.id }).then(reload)
          return (
            <ItemRow key={item.id} itemKey={item.id} selected={selected === item.id} onSelect={() => select(item.id)}
              commands={[["编辑", () => edit(item)], ["删除", remove]]} remove={remove} run={run}>
              <FileCode2 className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
              <Details title={item.name} description={[item.version, item.description].filter(Boolean).join(" · ")} />
              <Switch aria-label={"启用 " + item.name} checked={item.enabled} disabled={pending.has(item.id)}
                onCheckedChange={value => run(() => toggle(item, value))} />
            </ItemRow>
          )
        })}
        {!items.length && <Empty>还没有用户脚本</Empty>}
      </ListRows>
      <Status feedback={feedback} />
    </div>
  )
}
