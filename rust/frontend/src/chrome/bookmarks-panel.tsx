import { ArrowLeft, Bookmark, BookmarkPlus, ChevronRight, Folder, Pencil, Trash2, X } from "lucide-react"
import { useState } from "react"
import { IconButton } from "@/components/icon-button"
import { Button } from "@/components/ui/button"
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu"
import { ScrollArea } from "@/components/ui/scroll-area"
import { Separator } from "@/components/ui/separator"
import type { BookmarkEntry } from "@/lib/bookmarks"
import { action, send } from "@/lib/chrome"

function bookmarkItem(id: string, operation: "open" | "edit" | "delete") {
  send("bookmark_item", { id, operation })
}

export function BookmarksPanel({ entries, fromMore }: { entries: BookmarkEntry[]; fromMore: boolean }) {
  const [surface, setSurface] = useState<HTMLElement | null>(null)
  const [parents, setParents] = useState<BookmarkEntry[]>([])
  const folder = parents.at(-1)
  const items = folder ? folder.children ?? [] : entries

  function back() {
    if (folder) {
      setParents(current => current.slice(0, -1))
      surface?.focus({ preventScroll: true })
    } else {
      send("dismiss")
    }
  }

  return (
    <section id="bookmarks-panel" aria-labelledby="bookmarks-title" tabIndex={-1} ref={setSurface}
      className="flex h-full flex-col outline-none" onKeyDown={event => {
        if (event.key === "Escape" && folder && !event.defaultPrevented) {
          event.stopPropagation()
          event.preventDefault()
          back()
        }
      }}>
      <header className="flex shrink-0 items-center gap-1.5 border-b px-2 py-1.5">
        {(folder || fromMore) &&
          <IconButton icon={ArrowLeft} size="icon-xs" label={folder ? "返回上一级" : "返回更多操作"} onClick={back} />}
        <h2 id="bookmarks-title" className="min-w-0 flex-1 truncate px-0.5 text-[13px] font-medium" title={folder?.name}>
          {folder?.name ?? "收藏夹"}
        </h2>
        <IconButton icon={X} size="icon-xs" label="关闭收藏夹" data-dismiss onClick={() => action("bookmarks")} />
      </header>
      <ScrollArea key={folder?.id ?? "root"} className="min-h-0 flex-1" type="auto">
        <div className="space-y-1 p-1.5 pr-2.5">
          {!folder && (
            <>
              <div className="grid grid-cols-2 gap-1">
                <Button type="button" size="sm" variant="secondary" className="min-w-0 px-1 text-xs"
                  data-action="add_bookmark" onClick={() => action("add_bookmark")}>
                  <BookmarkPlus className="size-4 text-primary" aria-hidden="true" />添加到收藏夹
                </Button>
                <Button type="button" size="sm" variant="secondary" className="min-w-0 px-1 text-xs"
                  data-action="bookmark_manager" onClick={() => action("bookmark_manager")}>
                  <Bookmark className="size-4 text-primary" aria-hidden="true" />书签管理器
                </Button>
              </div>
              {items.length > 0 && <Separator className="my-1.5" />}
            </>
          )}
          {items.length === 0 && <p className="px-2 py-2.5 text-xs text-muted-foreground">{folder ? "空文件夹" : "暂无收藏"}</p>}
          {items.map(item => {
            const name = item.name || item.url
            const row = "w-full min-w-0 justify-start px-2 text-left text-xs"
            if (item.type === "folder") {
              return (
                <Button key={item.id} type="button" size="sm" variant="ghost" title={name} className={row}
                  onClick={() => {
                    setParents(current => [...current, item])
                    surface?.focus({ preventScroll: true })
                  }}>
                  <Folder className="size-4 text-primary" aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate">{name}</span>
                  <ChevronRight className="size-3.5 text-muted-foreground" aria-hidden="true" />
                </Button>
              )
            }
            return (
              <ContextMenu key={item.id} modal={false}>
                <ContextMenuTrigger asChild>
                  <Button type="button" size="sm" variant="ghost" title={item.url} className={row}
                    onClick={() => bookmarkItem(item.id, "open")} onAuxClick={event => {
                      if (event.button !== 1) return
                      event.preventDefault()
                      bookmarkItem(item.id, "delete")
                    }}>
                    <Bookmark className="size-4 text-muted-foreground" aria-hidden="true" />
                    <span className="truncate">{name}</span>
                  </Button>
                </ContextMenuTrigger>
                <ContextMenuContent container={surface} collisionBoundary={surface} collisionPadding={6}>
                  <ContextMenuItem onSelect={() => bookmarkItem(item.id, "edit")}><Pencil />编辑书签</ContextMenuItem>
                  <ContextMenuItem variant="destructive" onSelect={() => bookmarkItem(item.id, "delete")}><Trash2 />删除书签</ContextMenuItem>
                </ContextMenuContent>
              </ContextMenu>
            )
          })}
        </div>
      </ScrollArea>
    </section>
  )
}
