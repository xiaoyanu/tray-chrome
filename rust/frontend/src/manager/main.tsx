import { useEffect } from "react"
import { createRoot } from "react-dom/client"
import { request, setTheme, type Panel, type SettingsTab } from "@/lib/manager"
import { Bookmarks } from "./bookmarks"
import { Groups } from "./groups"
import { History } from "./history"
import { Settings } from "./settings"
import { EditorProvider } from "./editor"
import { Status, useFeedback } from "./common"
import "@/theme.css"

function Manager({ panel, tab }: { panel: Panel; tab: SettingsTab }) {
  const { run, feedback } = useFeedback()
  useEffect(() => { run(() => request("ready")) }, [])
  return (
    <EditorProvider>
      {panel === "scripts" ? <Settings initial={tab} />
        : <main className="h-full overflow-y-auto [scrollbar-width:thin]">
            <div className="mx-auto grid min-w-0 max-w-4xl gap-3 px-3.5 py-4 sm:px-6 sm:py-5">
              {panel === "bookmarks" && <Bookmarks />}
              {panel === "history" && <History />}
              {panel === "groups" && <Groups />}
            </div>
          </main>}
      <Status id="manager-connection-status" feedback={feedback} />
    </EditorProvider>
  )
}

const context = window.trayChromeManager
if (context) {
  document.documentElement.dataset.panel = context.panel
  setTheme(context.dark)
  createRoot(document.getElementById("root")!).render(<Manager panel={context.panel} tab={context.tab} />)
}
