export interface BookmarkEntry {
  id: string
  type: "folder" | "url"
  name: string
  url?: string
  children?: BookmarkEntry[]
}
