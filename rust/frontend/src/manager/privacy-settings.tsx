import { useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { InputOTP } from "@/components/ui/input-otp"
import { Label } from "@/components/ui/label"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { Switch } from "@/components/ui/switch"
import { request, useManagerEvent, type PrivacySettings } from "@/lib/manager"
import { Field, Status, useFeedback } from "./common"
import { stringField, useEditor } from "./editor"

const pinPattern = "[0-9]{4}"
const choices = [[0, "每次收起立即锁定"], [1, "1 分钟"], [5, "5 分钟"], [15, "15 分钟"], [30, "30 分钟"]] as const
const eraseWarning = "连续输错 5 次将永久清除 data 文件夹内的所有数据（书签、历史、登录状态、脚本、设置等），且无法恢复。"

function PinField({ name, label }: { name: string; label: string }) {
  const id = "privacy-" + name
  return (
    <Field id={id} label={label}>
      <InputOTP id={id} name={name} minLength={4} required />
    </Field>
  )
}

export function PrivacySettingsPage() {
  const [settings, setSettings] = useState<PrivacySettings>()
  const { show } = useEditor()
  const { run, feedback } = useFeedback()

  async function save(op: string, args?: Record<string, unknown>) {
    setSettings(await request<PrivacySettings>("privacy_" + op, args))
  }

  useEffect(() => { run(() => save("get")) }, [])
  useManagerEvent(event => {
    if (event.event === "privacy_changed") setSettings(event.settings)
  })

  function edit(op: "enable" | "disable" | "change" | "erase", enabled?: boolean, path?: string) {
    const newPin = op === "enable" || op === "change"
    const erase = op === "erase" && enabled
    const titles = { enable: "设置隐私密码", disable: "关闭隐私模式", change: "修改密码", erase: enabled ? "开启抹除模式" : "关闭抹除模式" }

    show({
      title: titles[op],
      description: erase ? eraseWarning + " 当前数据目录为 " + path + "。" : undefined,
      confirm: erase ? "确认开启抹除模式" : "确认",
      destructive: erase,
      content: <>
        {op !== "enable" && <PinField name="current" label="当前密码" />}
        {newPin && <>
          <PinField name="pin" label="新的 4 位数字密码" />
          <PinField name="confirmation" label="再次输入新密码" />
        </>}
      </>,
      submit: data => {
        const current = stringField(data, "current")
        const pin = stringField(data, "pin")
        const confirmation = stringField(data, "confirmation")
        const validPin = new RegExp("^" + pinPattern + "$")
        if ((op !== "enable" && !validPin.test(current)) || (newPin && !validPin.test(pin))) {
          throw new Error("请输入 4 位数字密码")
        }
        if (newPin && pin !== confirmation) throw new Error("两次输入的密码不一致")
        return save(op, { current, pin, confirmation, enabled })
      },
    })
  }

  return (
    <section className="grid gap-4 rounded-lg border bg-card p-4">
      <p className="text-sm text-muted-foreground">忘记密码无法找回。隐私模式只锁定界面，不会加密数据。</p>
      {settings && <>
        <div className="flex items-center justify-between gap-4">
          <Label htmlFor="privacy-enable">启用隐私模式</Label>
          <Switch id="privacy-enable" checked={settings.enabled}
            onCheckedChange={value => edit(value ? "enable" : "disable")} />
        </div>
        {settings.enabled && <Button type="button" variant="outline" className="justify-self-start"
          onClick={() => edit("change")}>修改密码</Button>}
        <div className="flex flex-wrap items-center justify-between gap-3 border-t pt-4">
          <Label htmlFor="privacy-timeout">自动锁定</Label>
          <Select value={String(settings.minutes)}
            onValueChange={value => run(() => save("timeout", { minutes: Number(value) }))}>
            <SelectTrigger id="privacy-timeout"><SelectValue /></SelectTrigger>
            <SelectContent>{choices.map(([value, label]) => (
              <SelectItem key={value} value={String(value)}>{label}</SelectItem>
            ))}</SelectContent>
          </Select>
        </div>
        <div className="flex items-center justify-between gap-4 border-t pt-4">
          <Label htmlFor="privacy-erase">抹除模式</Label>
          <Switch id="privacy-erase" checked={settings.erase} disabled={!settings.enabled}
            onCheckedChange={value => {
              if (value) {
                run(async () => edit("erase", true, await request<string>("privacy_erase_path")))
              } else {
                edit("erase", false)
              }
            }} />
        </div>
      </>}
      {feedback && <Status id="privacy-status" feedback={feedback} />}
    </section>
  )
}
