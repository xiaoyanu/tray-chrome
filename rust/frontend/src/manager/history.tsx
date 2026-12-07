import { Globe, History as HistoryIcon, RefreshCw, Trash2 } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { request } from "@/lib/manager"
import { Details, Empty, ItemRow, ListRows, PanelHeading, SearchBox, Status, Toolbar, useFeedback } from "./common"
import { useEditor } from "./editor"

type Visit = { Title: string; Url: string; VisitedAt: string }

export function History() {
  const { show } = useEditor()
  const { run, feedback } = useFeedback()
  const [visits, setVisits] = useState<Visit[]>([])
  const [selected, select] = useState("")
  const [search, setSearch] = useState("")
  const [query, setQuery] = useState("")
  const serial = useRef(0)

  async function reload() {
    const ticket = ++serial.current
    const entries = await request<Visit[]>("list")
    if (ticket === serial.current) setVisits(entries)
  }

  useEffect(() => {
    const load = () => run(reload)
    load()
    window.addEventListener("focus", load)
    return () => window.removeEventListener("focus", load)
  }, [])

  const filtered = visits.filter(visit => (visit.Title + " " + visit.Url).toLowerCase().includes(query))

  return (
    <>
      <PanelHeading title="历史记录" icon={HistoryIcon} />
      <Toolbar>
        <SearchBox label="搜索标题或网址" value={search} onChange={setSearch} onSearch={() => setQuery(search.trim().toLowerCase())} />
        <Button type="button" variant="ghost" onClick={() => run(reload)}><RefreshCw />刷新</Button>
        <Button type="button" variant="outline" onClick={() => show({
          title: "清空历史记录", description: "将清空所有 Rust TrayChrome 实例共享的访问记录。",
          confirm: "确认清空", destructive: true,
          submit: async () => { await request("clear"); await reload() },
        })}><Trash2 />清空历史</Button>
      </Toolbar>
      <ListRows>
        {filtered.map((visit, index) => {
          const key = visit.Url + ":" + visit.VisitedAt + ":" + index
          const timestamp = new Date(visit.VisitedAt).toLocaleString()
          return (
            <ItemRow key={key} itemKey={key} selected={selected === key} onSelect={() => select(key)} run={run}
              commands={[["打开", () => request("open_url", { url: visit.Url })]]} title={visit.Url + "\n" + timestamp}>
              <Globe className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
              <Details title={visit.Title || visit.Url} description={visit.Url} />
              <time className="hidden shrink-0 text-xs tabular-nums text-muted-foreground min-[460px]:block" dateTime={visit.VisitedAt}>
                {timestamp}
              </time>
            </ItemRow>
          )
        })}
        {!filtered.length && <Empty>{query ? "没有匹配的历史记录" : "没有最近的访问记录"}</Empty>}
      </ListRows>
      <Status feedback={feedback || { text: filtered.length + " 条最近 7 天的记录" }} />
    </>
  )
}
