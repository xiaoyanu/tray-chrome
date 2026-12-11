import { Download, ExternalLink, RotateCw, Upload } from "lucide-react"
import { type ComponentProps, type ReactNode, useEffect, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group"
import { Slider } from "@/components/ui/slider"
import { Switch } from "@/components/ui/switch"
import { Textarea } from "@/components/ui/textarea"
import { displayHotkey, duplicateSettingsHotkey } from "@/lib/hotkeys"
import { request } from "@/lib/manager"
import { searchEngines, type SearchEngine } from "@/lib/search-engines"
import { Field, Status, type Feedback, type Task, useFeedback } from "./common"
import { HotkeyInput } from "./hotkey-input"
import { BLANK_PAGE, START_PAGE, toolbarOptions, type EditField, type SettingsDraft } from "./settings-state"

function Section({ title, children, ...props }: { title: string; children: ReactNode } & ComponentProps<"section">) {
  return (
    <section {...props} className="rounded-xl border bg-card px-3.5 py-3.5 min-[530px]:px-4">
      <h2 className="mb-3 text-sm font-semibold">{title}</h2>
      <div className="grid min-w-0 gap-3.5">{children}</div>
    </section>
  )
}

function Toggle({ id, label, checked, onChange }: { id: string; label: string; checked: boolean; onChange: (value: boolean) => void }) {
  return (
    <div className="flex items-center justify-between gap-3">
      <Label htmlFor={id} className="leading-snug">{label}</Label>
      <Switch id={id} checked={checked} className="shrink-0" onCheckedChange={onChange} />
    </div>
  )
}

function TextField({ id, label, value, onValue, ...props }: ComponentProps<typeof Input> & {
  id: string; label: string; value: string; onValue: (value: string) => void
}) {
  return (
    <Field id={id} label={label}>
      <Input id={id} value={value} onChange={event => onValue(event.target.value)} {...props} />
    </Field>
  )
}

function Radios({ label, value, choices, onValue }: {
  label: string; value: string; choices: readonly [id: string, name: string][]; onValue: (value: string) => void
}) {
  return (
    <RadioGroup aria-label={label} value={value} onValueChange={onValue} className="flex flex-wrap gap-x-4 gap-y-3">
      {choices.map(([id, name]) => (
        <div key={id} className="flex items-center gap-2">
          <RadioGroupItem id={id} value={id} />
          <Label htmlFor={id}>{name}</Label>
        </div>
      ))}
    </RadioGroup>
  )
}

export function WindowSettings({ draft, edit }: { draft: SettingsDraft["window"]; edit: EditField }) {
  return (
    <>
      <Section title="窗口尺寸">
        <div className="grid max-w-md grid-cols-2 gap-3">
          <TextField id="window-width" label="宽度（px）" inputMode="numeric" value={draft.width} onValue={value => edit("window", "width", value)} />
          <TextField id="window-height" label="高度（px）" inputMode="numeric" value={draft.height} onValue={value => edit("window", "height", value)} />
        </div>
      </Section>
      <Section title="窗口行为">
        <Toggle id="window-pinned" label="窗口置顶" checked={draft.pinned} onChange={value => edit("window", "pinned", value)} />
        <Toggle id="window-clean" label="极简模式（隐藏工具栏）" checked={draft.clean} onChange={value => edit("window", "clean", value)} />
        <Toggle id="window-animation" label="启用窗口动画" checked={draft.animation} onChange={value => edit("window", "animation", value)} />
      </Section>
    </>
  )
}

export function AppearanceSettings({ draft, edit, pickIcon, run }: {
  draft: SettingsDraft["appearance"]; edit: EditField; pickIcon: Task; run: (task: Task) => void
}) {
  const icons = ["默认图标", "钉钉", "飞书", "企业微信", "微信", "自定义"]
  const ids = ["default", "dingding", "feishu", "wecom", "weixin", "custom"]
  return (
    <>
      <Section title="地址栏与更多菜单">
        <Toggle id="address-at-top" label="地址栏放在顶部" checked={draft.addressAtTop} onChange={value => edit("appearance", "addressAtTop", value)} />
        <div className="border-t pt-3">
          <p className="mb-2.5 text-xs leading-relaxed text-muted-foreground">勾选的功能排在「更多」菜单首组。</p>
          <div id="toolbar-choices" className="grid grid-cols-2 gap-2 sm:grid-cols-3">
            {toolbarOptions.map(([id, name]) => (
              <div key={id} className="flex items-start gap-2 rounded-md bg-muted/60 px-2 py-2">
                <Checkbox id={"toolbar-" + id} className="shrink-0" checked={draft.toolbar.includes(id)}
                  onCheckedChange={value => {
                    const selected = toolbarOptions.filter(([item]) => item === id ? value === true : draft.toolbar.includes(item))
                    edit("appearance", "toolbar", selected.map(([item]) => item))
                  }} />
                <Label htmlFor={"toolbar-" + id} className="min-w-0 text-xs leading-4">{name}</Label>
              </div>
            ))}
          </div>
        </div>
        <div className="flex flex-wrap gap-1">
          <Button type="button" size="sm" variant="outline" id="toolbar-all" onClick={() => edit("appearance", "toolbar", toolbarOptions.map(([id]) => id))}>全选</Button>
          <Button type="button" size="sm" variant="ghost" id="toolbar-default" onClick={() => edit("appearance", "toolbar", draft.defaults)}>恢复默认</Button>
          <Button type="button" size="sm" variant="ghost" id="toolbar-none" onClick={() => edit("appearance", "toolbar", [])}>清空</Button>
        </div>
      </Section>
      <Section title="主题与圆角">
        <Toggle id="dark-theme" label="深色模式" checked={draft.dark} onChange={value => edit("appearance", "dark", value)} />
        <Toggle id="rounded-corners" label="启用圆角" checked={draft.rounded} onChange={value => edit("appearance", "rounded", value)} />
        <Toggle id="page-rounded" label="网页内容圆角" checked={draft.pageRounded} onChange={value => edit("appearance", "pageRounded", value)} />
        <TextField id="corner-radius" label="圆角半径（px）" type="number" min={0} max={200}
          value={draft.radius} className="max-w-32" onValue={value => edit("appearance", "radius", value)} />
      </Section>
      <Section title="窗口透明度">
        <div className="flex items-center gap-4">
          <Slider id="appearance-opacity" thumbLabel="窗口不透明度" className="h-7" value={[draft.opacity]}
            onValueChange={([value]) => edit("appearance", "opacity", value)} />
          <output id="opacity-percent" className="min-w-10 shrink-0 text-right text-xs tabular-nums text-primary">{draft.opacity}%</output>
        </div>
        <p className="text-xs text-muted-foreground">0% 收起窗口，唤出时恢复应用前的不透明度。</p>
      </Section>
      <Section id="icon-settings" title="托盘图标">
        <Radios label="托盘图标" value={draft.icon.name} choices={ids.map((id, i) => [id, icons[i]])}
          onValue={name => edit("appearance", "icon", { ...draft.icon, name })} />
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" id="pick-custom-icon" variant="outline" size="sm" onClick={() => run(pickIcon)}><Upload />选择自定义图标</Button>
          <output id="custom-icon-name" className="min-w-0 truncate text-xs text-muted-foreground" title={draft.icon.path}>
            {draft.icon.path.split(/[\\/]/).pop()}
          </output>
        </div>
      </Section>
    </>
  )
}

export function BrowserSettings({ draft, edit, restart, feedback }: {
  draft: SettingsDraft["browser"]; edit: EditField; restart: () => void; feedback?: Feedback
}) {
  const custom = useRef("")
  const home = draft.home === START_PAGE ? "start" : draft.home === BLANK_PAGE ? "blank" : "custom"
  const zoomLabel = draft.currentSite === "traychrome.invalid" ? "起始页缩放"
    : draft.currentSite ? draft.currentSite + " 网站缩放" : "当前网站缩放"
  return (
    <>
      <Section title="地址栏搜索">
        <Field id="default-search-engine" label="默认搜索引擎">
          <Select value={draft.searchEngine} onValueChange={value => edit("browser", "searchEngine", value as SearchEngine)}>
            <SelectTrigger id="default-search-engine"><SelectValue /></SelectTrigger>
            <SelectContent>
              {searchEngines.map(([id, label]) => <SelectItem key={id} value={id}>{label}</SelectItem>)}
            </SelectContent>
          </Select>
        </Field>
      </Section>
      <Section title="页面显示">
        <Radios label="浏览模式" value={draft.mobile ? "mobile-mode" : "desktop-mode"}
          choices={[["mobile-mode", "手机模式"], ["desktop-mode", "桌面模式"]]}
          onValue={value => edit("browser", "mobile", value === "mobile-mode")} />
        <div className="grid max-w-xl items-start gap-3 min-[650px]:grid-cols-2">
          <TextField id="default-zoom" label="默认缩放（30–300%）" inputMode="decimal" maxLength={10}
            value={draft.zoom} onValue={value => edit("browser", "zoom", value)} />
          <TextField id="current-zoom" label={zoomLabel + "（%）"} inputMode="decimal" maxLength={10}
            value={draft.currentZoom} disabled={!draft.currentSite} onValue={value => edit("browser", "currentZoom", value)} />
        </div>
      </Section>
      <Section title="首页与新标签页">
        <Field id="home-choice" label="首页类型">
          <Select value={home} onValueChange={choice => {
            if (home === "custom") custom.current = draft.home
            edit("browser", "home", choice === "custom" ? custom.current : choice === "start" ? START_PAGE : BLANK_PAGE)
          }}>
            <SelectTrigger id="home-choice"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="start">内置起始页</SelectItem>
              <SelectItem value="blank">纯空白页（about:blank）</SelectItem>
              <SelectItem value="custom">自定义网址</SelectItem>
            </SelectContent>
          </Select>
        </Field>
        {home === "custom" && <TextField id="home-url" label="网址" placeholder="https://example.com"
          spellCheck={false} value={draft.home} onValue={value => edit("browser", "home", value)} />}
      </Section>
      <Section title="代理服务器">
        <Toggle id="proxy-enabled" label="启用代理" checked={draft.enabled} onChange={value => edit("browser", "enabled", value)} />
        <TextField id="proxy-address" label="代理地址" placeholder="127.0.0.1:7890"
          spellCheck={false} value={draft.address} onValue={value => edit("browser", "address", value)} />
        <Status id="proxy-status" feedback={feedback || { text: draft.pending ? "代理设置已保存，重启后生效。" : "修改代理后请重启浏览器。" }} />
        <Button type="button" id="proxy-restart" variant="outline" className="w-fit" onClick={restart}><RotateCw />重启实例（使代理生效）</Button>
      </Section>
    </>
  )
}

export function AdsSettings({ draft, edit, run }: {
  draft: SettingsDraft["ads"]; edit: EditField; run: (task: Task) => void
}) {
  return (
    <>
      <Section title="网站过滤">
        <Toggle id="ad-enabled" label="启用广告拦截" checked={draft.enabled} onChange={value => edit("ads", "enabled", value)} />
        <div className="flex items-center justify-between gap-2">
          <Label htmlFor="ad-rules">拦截规则（每行一条）</Label>
          <Button type="button" id="ad-defaults" variant="outline" size="sm"
            onClick={() => run(async () => edit("ads", "rules", await request<string>("ad_defaults")))}>加载默认规则</Button>
        </div>
        <Textarea id="ad-rules" spellCheck={false} value={draft.rules} className="min-h-36 font-mono text-xs"
          onChange={event => edit("ads", "rules", event.target.value)} />
        <Field id="ad-allow" label="允许规则（优先于拦截规则）">
          <Textarea id="ad-allow" spellCheck={false} value={draft.allow} className="min-h-24 font-mono text-xs"
            onChange={event => edit("ads", "allow", event.target.value)} />
        </Field>
      </Section>
    </>
  )
}

export function HotkeysSettings({ draft, edit, errors }: {
  draft: SettingsDraft["hotkeys"]
  edit: EditField
  errors: Partial<Record<"boss" | "lock", string>>
}) {
  const duplicate = duplicateSettingsHotkey(draft.enabled, draft.boss, draft.lock)
  const duplicateError = duplicate ? "两个快捷键不能使用同一组合键" : undefined
  return (
    <>
      <Section title="全局快捷键">
        <Toggle id="boss-enabled" label="启用显示／隐藏快捷键" checked={draft.enabled} onChange={value => edit("hotkeys", "enabled", value)} />
        <div className="grid max-w-xl items-start gap-3 min-[650px]:grid-cols-2">
          <Field id="boss-hotkey" label="显示／隐藏">
            <HotkeyInput id="boss-hotkey" value={draft.boss} reset="Alt+X" error={duplicateError ?? errors.boss}
              onValue={value => edit("hotkeys", "boss", value)} />
          </Field>
          <Field id="lock-hotkey" label="锁定／解锁（留空关闭）">
            <HotkeyInput id="lock-hotkey" value={draft.lock} error={duplicateError ?? errors.lock}
              onValue={value => edit("hotkeys", "lock", value)} />
          </Field>
        </div>
        <Toggle id="hotkey-media" label="快捷键隐藏时静音并暂停播放" checked={draft.pause} onChange={value => edit("hotkeys", "pause", value)} />
        <p id="active-hotkeys" className="text-xs text-muted-foreground">
          本实例显示／隐藏 {displayHotkey(draft.actualBoss)}，锁定／解锁 {displayHotkey(draft.actualLock)}{draft.bossOverride || draft.lockOverride ? "（含实例专用键）" : ""}
        </p>
      </Section>
      <Section title="浏览器快捷键">
        <dl className="grid gap-2">
          {[
            ["新建／关闭／恢复标签", "Ctrl+T ／ Ctrl+W ／ Ctrl+Shift+T"],
            ["聚焦地址栏／页内查找／历史记录", "Ctrl+L ／ Ctrl+F ／ Ctrl+H"],
            ["极简模式／设置", "Ctrl+Shift+B ／ Ctrl+Shift+,"],
          ].map(([label, keys]) => <div key={label} className="flex flex-wrap justify-between gap-1 text-xs">
            <dt>{label}</dt><dd className="font-mono text-muted-foreground">{keys}</dd>
          </div>)}
        </dl>
        <p className="text-xs text-muted-foreground">极简模式下按住 Alt 左键拖动网页可移动窗口。</p>
      </Section>
    </>
  )
}

export function AboutSettings({ active }: { active: boolean }) {
  const { run, feedback, setFeedback } = useFeedback()
  const [version, setVersion] = useState("")
  const [checking, setChecking] = useState(false)
  const [available, setAvailable] = useState("")

  useEffect(() => {
    if (active && !version) run(async () => setVersion((await request<{ version: string }>("about")).version))
  }, [active, version])

  if (!active) return null
  return (
    <section id="about-settings" className="grid gap-3">
      <Section title="TrayChrome">
        <p className="text-sm text-muted-foreground">当前版本 <strong id="about-version" className="font-medium text-foreground">{version}</strong></p>
        <div className="flex flex-wrap gap-2">
          <Button type="button" id="check-update" disabled={checking} onClick={() => run(async () => {
            setChecking(true)
            setAvailable("")
            setFeedback({ text: "正在检查更新…" })
            try {
              const { newer, tag } = await request<{ newer: boolean; tag?: string }>("check_update")
              setAvailable(newer && tag ? tag : "")
              setFeedback({ text: newer ? "发现 Rust 版 " + tag : tag ? "当前已是最新的 Rust 版。" : "GitHub 暂无 Rust 版发行包。" })
            } finally { setChecking(false) }
          })}><RotateCw />检查更新</Button>
          <Button type="button" id="project-page" variant="outline" onClick={() => run(() => request("project_page"))}><ExternalLink />GitHub</Button>
          <Button type="button" id="release-page" variant="outline" onClick={() => run(() => request("release_page"))}>发行版本</Button>
          {available && <Button type="button" id="download-update" variant="outline" onClick={() => run(() => request("download_update", { version: available }))}><Download />下载新版</Button>}
        </div>
        <Status id="about-status" feedback={feedback} />
      </Section>
      <Section title="命令行">
        <pre className="overflow-auto rounded-md bg-muted p-3 font-mono text-xs leading-relaxed">{[
          "traychrome-rust.exe --url https://example.com --open",
          "traychrome-rust.exe --clean --size 500x640",
          'traychrome-rust.exe --app-group "C:\\Groups\\work.json"',
          "traychrome-rust.exe --help",
        ].join("\n")}</pre>
      </Section>
    </section>
  )
}
