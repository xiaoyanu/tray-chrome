import { AppWindow, FolderUp, LayoutGrid, Plus, RefreshCw, Upload } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { Textarea } from "@/components/ui/textarea"
import { displayHotkey, normalizeHotkey } from "@/lib/hotkeys"
import { message, request, useManagerEvent } from "@/lib/manager"
import {
  ActionMenu, Details, Empty, Field, ItemRow, ListRows, PanelHeading, Status, Toolbar, type Command, useFeedback,
} from "./common"
import { stringField, useEditor, useEditorFieldError } from "./editor"
import { HotkeyInput } from "./hotkey-input"

interface Entry {
  url?: string
  tabs?: string[]
  name?: string
  width?: number
  height?: number
  left?: number | null
  top?: number | null
  clean?: boolean
  hotkey?: string
  icon?: string | null
}
type Group = { id: string; name: string }
type Running = { pid: number; entry: Entry }
type Instances = { rows: Running[]; local: number; unavailable: number[] }

const icons = new Map<string, Promise<string>>()
function iconPreview(path: string): Promise<string> {
  const cached = icons.get(path)
  if (cached) return cached
  if (icons.size >= 32) icons.clear()
  const promise = request<string>("icon_preview", { icon: path }).catch(() => {
    return path ? iconPreview("") : ""
  })
  icons.set(path, promise)
  return promise
}

function AppIcon({ path = "" }: { path?: string | null }) {
  const [image, setImage] = useState("")
  useEffect(() => {
    let active = true
    void iconPreview(path || "").then(source => { if (active) setImage(source) })
    return () => { active = false }
  }, [path])
  return image
    ? <img src={image} alt="" className="size-7 shrink-0 rounded-sm object-contain" />
    : <AppWindow className="size-7 shrink-0 p-1 text-muted-foreground" aria-hidden="true" />
}

const duplicateHotkey = "此快捷键与组内其他条目重复。"

function EntryFields({ entry, taken }: { entry: Entry; taken: readonly (string | undefined)[] }) {
  const [hotkey, setHotkey] = useState(entry.hotkey ?? "")
  const fieldError = useEditorFieldError("group-entry-hotkey")
  const key = normalizeHotkey(hotkey)
  const error = key && taken.includes(key) ? duplicateHotkey : fieldError?.text
  const [icon, setIcon] = useState(entry.icon || "")
  const [preview, setPreview] = useState(icon)
  const { run, setFeedback, feedback } = useFeedback()
  return (
    <>
      <Field id="group-entry-urls" label="网页地址（每行一个，第一行为当前标签）">
        <Textarea id="group-entry-urls" name="urls" required spellCheck={false}
          defaultValue={[entry.url, ...(entry.tabs || [])].filter(Boolean).join("\n")} />
      </Field>
      <Field id="group-entry-name" label="备注">
        <Input id="group-entry-name" name="name" defaultValue={entry.name} />
      </Field>
      <div className="grid grid-cols-2 gap-3">
        <Field id="group-entry-width" label="宽度">
          <Input id="group-entry-width" name="width" type="number" defaultValue={entry.width || 360} />
        </Field>
        <Field id="group-entry-height" label="高度">
          <Input id="group-entry-height" name="height" type="number" defaultValue={entry.height || 640} />
        </Field>
      </div>
      <Field id="group-entry-hotkey" label="全局快捷键（留空关闭）">
        <HotkeyInput id="group-entry-hotkey" name="hotkey" value={hotkey} error={error} onValue={value => {
          fieldError?.clear()
          setHotkey(value)
        }} />
      </Field>
      <Field id="group-entry-icon" label="图标文件">
        <div className="flex flex-wrap items-center gap-2">
          <AppIcon path={preview} />
          <Input id="group-entry-icon" name="icon" className="min-w-0 flex-[1_1_120px]" value={icon}
            onBlur={() => setPreview(icon.trim())} onChange={event => setIcon(event.target.value)} />
          <Button type="button" variant="outline" size="sm" onClick={() => run(async () => {
            setFeedback(undefined)
            const file = await request<string | null>("pick_icon")
            if (file) { setIcon(file); setPreview(file) }
          })}><Upload />更换图标</Button>
        </div>
      </Field>
      <Status id="group-icon-status" feedback={feedback} />
      <div className="flex items-center gap-2">
        <Checkbox id="group-entry-clean" name="clean" defaultChecked={entry.clean} />
        <Label htmlFor="group-entry-clean">极简模式</Label>
      </div>
    </>
  )
}

export function Groups() {
  const { show, open } = useEditor()
  const { run, setFeedback, feedback } = useFeedback()
  const [groups, setGroups] = useState<Group[]>([])
  const [group, setGroup] = useState("")
  const [entries, setEntries] = useState<Entry[]>([])
  const [running, setRunning] = useState<Instances>({ rows: [], local: 0, unavailable: [] })
  const [selected, select] = useState("")
  const [busy, setBusy] = useState(true)
  const [launching, setLaunching] = useState(false)
  const serial = useRef(0)
  const loading = useRef(false)

  async function load(id = group, remember = false) {
    const ticket = ++serial.current
    loading.current = true
    setBusy(true)
    try {
      const list = await request<Group[]>("list")
      if (ticket !== serial.current) return
      const next = list.some(item => item.id === id) ? id : ""
      const apps = next ? await request<Entry[]>("get", { id: next }) : []
      const current = next ? null : await request<Instances>("current")
      if (ticket !== serial.current) return
      if (remember && next) await request("select", { id: next })
      if (ticket !== serial.current) return
      if (group !== next) select("")
      setGroups(list)
      setGroup(next)
      if (current) setRunning(current)
      else setEntries(apps)
    } finally {
      if (ticket === serial.current) {
        loading.current = false
        setBusy(false)
      }
    }
  }

  useEffect(() => {
    run(async () => {
      try { await load(await request<string | null>("selection") || "") }
      finally { setBusy(false) }
    })
  }, [])
  useManagerEvent(event => {
    if (event.event === "groups_activated" && !group && !loading.current && !open
      && !document.querySelector("[data-slot=dropdown-menu-content][data-state=open], [data-slot=context-menu-content][data-state=open]")) {
      run(() => load(""))
    }
  })

  async function save(next: Entry[]) {
    await request("save", { id: group, entries: next, expected: entries })
    await load()
  }

  function named(title: string, operation: (name: string) => Promise<Group>) {
    show({
      title,
      content: <Field id="group-name" label="组名"><Input id="group-name" name="name" required /></Field>,
      submit: async data => {
        const result = await operation(stringField(data, "name"))
        await load(result.id, true)
      },
    })
  }

  function edit(entry: Entry = {}, index = -1, pid?: number) {
    const taken = group ? entries.filter((_, position) => index !== position)
      .map(item => normalizeHotkey(item.hotkey ?? "")) : []
    show({
      title: pid ? "编辑运行中的 App" : index >= 0 ? "编辑 App" : "添加 App", confirm: pid ? "应用" : "保存",
      content: <EntryFields entry={entry} taken={taken} />,
      errorField: error => message(error).includes("快捷键") ? "group-entry-hotkey" : undefined,
      submit: async data => {
        const [url, ...tabs] = stringField(data, "urls").split(/\r?\n/).map(line => line.trim()).filter(Boolean)
          .map(line => line.includes("://") ? line : "https://" + line)
        if (!url) throw new Error("请至少填写一个网址")
        const next: Entry = {
          ...entry, url, tabs, name: stringField(data, "name").trim(), width: Number(data.get("width")), height: Number(data.get("height")),
          hotkey: stringField(data, "hotkey").trim(), icon: stringField(data, "icon").trim(), clean: data.has("clean"),
        }
        const key = normalizeHotkey(next.hotkey ?? "")
        if (key && taken.includes(key)) throw new Error(duplicateHotkey)
        if (pid) { await request("apply_instance", { pid, entry: next }); await load() }
        else if (!group) { await request("launch_new", { entry: next }); await load() }
        else if (index >= 0) await save(entries.map((item, position) => position === index ? next : item))
        else await save([...entries, next])
      },
    })
  }

  function capture() {
    if (!group) {
      named("保存当前全部 App", name => request("capture", { name }))
      return
    }
    show({
      title: "保存 App 组", description: "用当前所有运行实例覆盖所选组？包括隐藏到托盘的实例。",
      confirm: "覆盖", destructive: true,
      submit: async () => {
        await request("capture", { id: group, expected: entries })
        await load(group)
      },
    })
  }

  async function changeIcon(entry: Entry, index: number, pid?: number) {
    const icon = await request<string | null>("pick_icon")
    if (!icon) return
    if (pid) {
      await request("change_instance_icon", { pid, icon })
      await load()
    } else await save(entries.map((item, position) => position === index ? { ...entry, icon } : item))
  }

  async function closeInstance(pid: number) {
    await request("close_instance", { pid })
    setTimeout(() => run(() => load()), 450)
  }

  function row(entry: Entry, index: number, pid?: number) {
    const urls = [entry.url, ...(entry.tabs || [])].filter(Boolean)
    const name = entry.name || urls[0] || "起始页"
    const key = String(pid ?? index)
    const remove = pid ? () => closeInstance(pid) : () => save(entries.filter((_, position) => position !== index))
    const commands: Command[] = [["编辑", () => edit(entry, index, pid)], ["更换图标…", () => changeIcon(entry, index, pid)]]
    if (pid) commands.push(["显示窗口", () => request("show_instance", { pid })], ["关闭实例", remove])
    else commands.push(["启动", async () => {
      await request("launch_entry", { id: group, index })
      setFeedback({ text: "App 已启动到托盘" })
    }], ["删除", remove])
    return (
      <ItemRow key={key} itemKey={key} selected={key === selected} onSelect={() => select(key)} commands={commands}
        run={run} remove={remove} title={urls.join("\n")}>
        <AppIcon path={entry.icon} />
        <Details title={name} description={urls.join("；")} />
        {entry.hotkey && <span className="hidden shrink-0 rounded border px-1.5 py-0.5 text-xs text-muted-foreground min-[530px]:block">{displayHotkey(entry.hotkey)}</span>}
        {pid && <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{pid === running.local ? "本实例" : "PID " + pid}</span>}
      </ItemRow>
    )
  }

  const commands: Command[] = [
    ["导入组文件", async () => {
      const source = await request<Record<string, unknown> | null>("read_group_file")
      if (source) await load((await request<Group>("import", source)).id, true)
    }],
    ["在资源管理器中打开", () => group ? request("reveal_group", { id: group }) : request("open_folder")],
    ["另存组文件…", async () => {
      const path = await request<string | null>("save_group_file")
      if (path) {
        await request("export_file", { id: group || null, path })
        setFeedback({ text: "已保存 " + path })
      }
    }],
  ]
  if (group) commands.push(
    ["创建桌面快捷方式", async () => {
      const path = await request<string>("shortcut", { id: group })
      setFeedback({ text: "已创建 " + path })
    }],
    ["复制为新组…", () => named("复制 App 组", name => request("create", { name, entries }))],
    ["移除配置", () => show({
      title: "移除组配置", description: "将移除选中的组文件。运行中的 App 会继续运行。",
      confirm: "移除", destructive: true,
      submit: async () => { await request("delete", { id: group }); await load("") },
    })],
  )
  const count = group ? entries.length : running.rows.length

  return (
    <>
      <PanelHeading title="App 组管理" icon={LayoutGrid} />
      <Toolbar>
        <Select disabled={busy || launching} value={group || "@running"} onValueChange={id => {
            if (id === "@create") named("新建 App 组", name => request("create", { name }))
            else run(() => load(id === "@running" ? "" : id, true))
          }}>
          <SelectTrigger id="app-group" aria-label="选择 App 组" className="max-w-56"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem value="@running">当前运行中</SelectItem>
            {groups.map(item => <SelectItem key={item.id} value={item.id}>{item.name}</SelectItem>)}
            <SelectItem value="@create">＋ 新建组…</SelectItem>
          </SelectContent>
        </Select>
        <Button type="button" disabled={!group || busy || launching} onClick={() => run(async () => {
          setLaunching(true)
          setFeedback({ text: "正在启动 App 组…" })
          try { await request("launch", { id: group }) }
          finally { setLaunching(false) }
        })}>加载组</Button>
      </Toolbar>
      <Toolbar id="tools">
        <Button type="button" variant="outline" disabled={busy} onClick={() => edit()}><Plus />添加 App</Button>
        <Button type="button" variant="outline" disabled={busy} onClick={capture}><FolderUp />{group ? "把所有已开 App 保存成组" : "保存全部为新组…"}</Button>
        <ActionMenu label="更多" commands={commands} run={run} />
        <Button type="button" variant="ghost" disabled={busy} onClick={() => run(() => load())}><RefreshCw />刷新</Button>
      </Toolbar>
      <ListRows>
        {group ? entries.map((entry, index) => row(entry, index)) : running.rows.map(({ entry, pid }, index) => row(entry, index, pid))}
        {!count && <Empty>{busy ? "正在读取 App…" : group ? "组内没有 App，点击「添加 App」开始" : "没有可读取的实例"}</Empty>}
      </ListRows>
      <Status feedback={feedback || {
        text: count + " 个 App" + (!group && running.unavailable.length ? " · 无法读取实例 " + running.unavailable.join("、") : ""),
      }} />
    </>
  )
}
