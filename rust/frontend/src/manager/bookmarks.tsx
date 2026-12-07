import { Bookmark, ChevronRight, FileText, Folder, FolderPlus, Plus, RefreshCw } from "lucide-react"
import { useEffect, useMemo, useRef, useState, type DragEvent } from "react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { chooseFile, download, request, useManagerEvent } from "@/lib/manager"
import {
  ActionMenu, Details, Empty, Field, ItemRow, ListRows, PanelHeading, SearchBox, Status, Toolbar, useFeedback,
} from "./common"
import { stringField, useEditor } from "./editor"

interface BookmarkEntry {
  id: string
  type: "folder" | "url"
  name: string
  url?: string
  children?: BookmarkEntry[]
}

const folderPrefix = "folder:"

function indexTree(entries: BookmarkEntry[]) {
  const index = new Map<string, { item: BookmarkEntry; parent: string; path: string }>()
  function visit(items: BookmarkEntry[], parent: string, prefix: string) {
    for (const item of items) {
      const path = prefix ? prefix + " / " + item.name : item.name
      index.set(item.id, { item, parent, path })
      if (item.children) visit(item.children, item.id, path)
    }
  }
  visit(entries, "", "")
  return index
}

function filterTree(entries: BookmarkEntry[], query: string): BookmarkEntry[] {
  return entries.flatMap(item => {
    const children = filterTree(item.children || [], query)
    const matches = (item.name + " " + (item.url || "")).toLowerCase().includes(query)
    return matches || children.length ? [{ ...item, children }] : []
  })
}

export function Bookmarks() {
  const { show } = useEditor()
  const { run, feedback, setFeedback } = useFeedback()
  const [bookmarks, setBookmarks] = useState<BookmarkEntry[]>([])
  const [selected, select] = useState("")
  const [folder, setFolder] = useState("")
  const [expanded, setExpanded] = useState(new Set<string>())
  const [search, setSearch] = useState("")
  const [query, setQuery] = useState("")
  const serial = useRef(0)
  const reveal = useRef<string | null>(null)
  const index = useMemo(() => indexTree(bookmarks), [bookmarks])
  const folders = [...index.values()].filter(entry => entry.item.type === "folder")
  const visible = query ? filterTree(bookmarks, query) : bookmarks

  async function reload() {
    const ticket = ++serial.current
    const entries = await request<BookmarkEntry[]>("list")
    if (ticket === serial.current) {
      const next = indexTree(entries)
      setBookmarks(entries)
      select(current => next.has(current) ? current : "")
      setFolder(current => next.has(current) ? current : "")
    }
    return entries
  }

  useEffect(() => { run(reload) }, [])
  useEffect(() => {
    if (reveal.current === null) return
    const id = reveal.current
    reveal.current = null
    const row = Array.from(document.querySelectorAll<HTMLElement>("#rows [data-key]"))
      .find(element => element.dataset.key === id)
    row?.scrollIntoView({ block: "nearest" })
    if (!id) document.getElementById("rows")?.scrollIntoView({ block: "start" })
  }, [folder, expanded])

  useManagerEvent(event => {
    if (event.event === "bookmarks_changed") run(reload)
    if (event.event === "bookmark_edit") run(async () => {
      const fresh = indexTree(await reload()).get(event.id)
      if (!fresh) throw new Error("书签已被删除。")
      select(fresh.item.id)
      edit(fresh.item.type, fresh.item, fresh.parent)
    })
  })

  function target() {
    const entry = index.get(selected)
    return entry?.item.type === "folder" ? selected : entry?.parent || folder
  }

  function expand(id: string) {
    if (!id) return
    setExpanded(current => new Set(current).add(id))
  }

  function toggle(id: string) {
    setExpanded(current => {
      const next = new Set(current)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  function selectFolder(id: string) {
    reveal.current = id
    setFolder(id)
    setQuery("")
    setSearch("")
    select(id)
    setExpanded(current => {
      const next = new Set(current)
      for (let ancestor = id; ancestor; ancestor = index.get(ancestor)?.parent || "") next.add(ancestor)
      return next
    })
  }

  function edit(kind: BookmarkEntry["type"], item?: BookmarkEntry, parent = target()) {
    show({
      title: item ? "编辑书签" : kind === "url" ? "添加收藏" : "新建文件夹",
      content: <>
        <Field id="bookmark-name" label="名称">
          <Input id="bookmark-name" name="name" defaultValue={item?.name} required />
        </Field>
        {kind === "url" && <Field id="bookmark-url" label="网址">
          <Input id="bookmark-url" name="url" defaultValue={item?.url} spellCheck={false} required />
        </Field>}
      </>,
      submit: async data => {
        const saved = await request<BookmarkEntry>(item ? "edit" : "add", {
          id: item?.id, parent: parent || null, name: stringField(data, "name"),
          url: kind === "url" ? stringField(data, "url").trim() : undefined,
          expected: item ? { name: item.name, url: item.url } : undefined,
        })
        if (saved?.id) select(saved.id)
        expand(parent)
        await reload()
      },
    })
  }

  async function move(id: string, parent: string) {
    await request("move", { id, parent: parent || null })
    expand(parent)
    await reload()
  }

  function moveDialog(item: BookmarkEntry) {
    function valid(id: string) {
      for (let node = id; node; node = index.get(node)?.parent || "") {
        if (node === item.id) return false
      }
      return true
    }
    show({
      title: "移动书签", confirm: "移动",
      content: <Field id="bookmark-destination" label="目标目录">
        <Select name="parent" defaultValue={folderPrefix}>
          <SelectTrigger id="bookmark-destination"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem value={folderPrefix}>全部书签</SelectItem>
            {folders.filter(entry => valid(entry.item.id)).map(entry => (
              <SelectItem key={entry.item.id} value={folderPrefix + entry.item.id}>{entry.path}</SelectItem>
            ))}
          </SelectContent>
        </Select>
      </Field>,
      submit: data => move(item.id, stringField(data, "parent").slice(folderPrefix.length)),
    })
  }

  function drop(event: DragEvent, parent: string, targetId?: string) {
    event.preventDefault()
    event.stopPropagation()
    const id = event.dataTransfer.getData("text/plain")
    if (id !== targetId && index.has(id)) run(() => move(id, parent))
  }

  function tree(entries: BookmarkEntry[], depth = 0) {
    return entries.map(item => {
      const isFolder = item.type === "folder"
      const isOpen = Boolean(query) || expanded.has(item.id)
      const parent = index.get(item.id)?.parent || ""
      const remove = () => request("delete", { id: item.id, expected: index.get(item.id)?.item }).then(reload)
      const open = () => isFolder ? expand(item.id) : request("open_url", { url: item.url })
      const indent = { marginInlineStart: Math.min(depth, 7) * 13 }
      return (
        <div key={item.id}>
          <ItemRow itemKey={item.id} selected={selected === item.id} onSelect={() => select(item.id)} run={run}
            draggable onDragStart={event => event.dataTransfer.setData("text/plain", item.id)}
            onDragOver={event => event.preventDefault()} onDrop={event => drop(event, isFolder ? item.id : parent, item.id)}
            className="last:border-b" remove={remove} title={item.url || item.name}
            commands={[["打开", open], ["编辑", () => edit(item.type, item, parent)], ["移动到…", () => moveDialog(item)], ["删除", remove]]}>
            {isFolder
              ? <Button type="button" variant="ghost" size="sm" aria-expanded={isOpen} style={indent}
                  className="min-w-0 flex-1 justify-start px-0.5" onClick={() => toggle(item.id)}>
                  <ChevronRight className={isOpen ? "size-3.5 rotate-90 text-muted-foreground" : "size-3.5 text-muted-foreground"} />
                  <Folder className="text-primary" />
                  <span className="truncate">{item.name}</span>
                </Button>
              : <>
                  <Bookmark className="size-4 shrink-0 text-muted-foreground" style={indent} aria-hidden="true" />
                  <Details title={item.name} description={item.url} />
                </>}
          </ItemRow>
          {isFolder && isOpen && tree(item.children || [], depth + 1)}
        </div>
      )
    })
  }

  async function importBookmarks() {
    const file = await chooseFile(".html,.htm,.json")
    if (!file) return
    if (file.size > 15 * 1024 * 1024) throw new Error("请选择小于 15 MB 的文件")
    const text = await file.text()
    const parent = target() || null
    const result = await (file.name.toLowerCase().endsWith(".json")
      ? request<{ imported: number; skipped: number }>("import_chrome", { document: JSON.parse(text), parent })
      : request<{ imported: number; skipped: number }>("import_html", { html: text, parent }))
    await reload()
    setFeedback({ text: "导入 " + result.imported + " 项，跳过 " + result.skipped + " 项" })
  }

  return (
    <>
      <PanelHeading title="书签管理器" icon={Bookmark} />
      <Toolbar>
        <SearchBox label="搜索名称或网址" value={search} onChange={setSearch} onSearch={() => setQuery(search.trim().toLowerCase())} />
        <Select value={folderPrefix + folder} onValueChange={value => selectFolder(value.slice(folderPrefix.length))}>
          <SelectTrigger aria-label="书签目录" className="max-w-48"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem value={folderPrefix}>全部书签</SelectItem>
            {folders.map(entry => <SelectItem key={entry.item.id} value={folderPrefix + entry.item.id}>{entry.path}</SelectItem>)}
          </SelectContent>
        </Select>
        <Button type="button" variant="ghost" onClick={() => {
          setExpanded(new Set())
          setSearch("")
          setQuery("")
        }}>全部折叠</Button>
      </Toolbar>
      <Toolbar id="tools">
        <Button type="button" onClick={() => edit("url")}><Plus />添加收藏</Button>
        <Button type="button" variant="outline" onClick={() => edit("folder")}><FolderPlus />新建文件夹</Button>
        <ActionMenu label="导入 / 导出" run={run} commands={[
          ["导入浏览器书签", importBookmarks],
          ["导出 HTML", async () => download("bookmarks.html", await request<string>("export_html"), "text/html;charset=utf-8")],
        ]} />
        <Button type="button" variant="ghost" onClick={() => run(() => request("open_config"))}><FileText />打开配置文件</Button>
        <Button type="button" variant="ghost" onClick={() => run(reload)}><RefreshCw />刷新</Button>
      </Toolbar>
      <ListRows onDragOver={event => event.preventDefault()} onDrop={event => drop(event, "")}>
        {visible.length ? tree(visible) : <Empty>{query ? "没有匹配的书签" : "收藏夹为空"}</Empty>}
      </ListRows>
      <Status feedback={feedback} />
    </>
  )
}
