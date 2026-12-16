import { cleanup, Image, keymap, Scroll, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { Window } from "nsh/desktop";
import type { Card, Studio } from "huige-native";
import compare from "../icons/compare.svg";
import gallery from "../icons/gallery.svg";
import undo from "../icons/undo.svg";
import { Action, caption, colors, heading, panel, row } from "./ui";
import { Catalog, type Section } from "./Shelf";
import { session } from "./session";
import { type Field, fields } from "./editor";

const labels = { positive: "正向提示词", negative: "负向提示词" };

export function Workbench(props: { studio: Studio; sample?: boolean }) {
  const editor = session(props.studio);
  const section = signal<Section>("illustration");
  const assistant = signal(false);
  const compareOpen = signal(false);
  const image = signal<Card | null>(null);
  const brief = signal("");
  const drafting = signal(false);
  const model = signal<"novelai" | "anima">("novelai");
  const editorWidth = signal(860);
  const confirmClose = signal(false);
  const close = () => Window.get("main")?.close();
  const editing = () => editor.composing() !== null || drafting();

  const running = signal(false);
  const result = signal("");
  const canSample = () => !!props.sample && !running() && !editing() && !confirmClose()
    && section() === "illustration" && !compareOpen() && editor.clean()
    && !!editor.state()?.head.positive.trim();
  let disposed = false;
  cleanup(() => { disposed = true; });

  async function sampleChart() {
    if (!canSample()) return;
    const revision = editor.state()!.head.version;
    const profile = model();
    const priorImage = image();
    running.set(true);
    result.set("");
    try {
      const card = await props.studio.sampleChart(revision, profile);
      if (disposed) return;
      // Never steal the canvas or jump workspaces on a late result.
      if (section() === "illustration" && !compareOpen() && !confirmClose()
          && editor.clean() && editor.state()?.head.version === revision
          && !drafting() && model() === profile && image() === priorImage) {
        image.set(card);
        result.set(card.title);
      } else {
        result.set("测试色卡已存入临时图库");
      }
    } catch {
      if (!disposed) result.set("测试图未确认，请核对版本和图库");
    } finally {
      if (!disposed) running.set(false);
    }
  }
  if (props.sample) keymap.bind("mod+shift+g", () => void sampleChart());

  function prompt(field: Field) {
    const conflict = () => editor.state()?.conflicts.includes(field);
    return <View testID={field + "-panel"}
      style={{ ...panel, flex: field === "positive" ? 3 : 2, minWidth: 0,
        transitionProperty: "colors", transitionDuration: 180,
        backgroundColor: editor.highlight().includes(field) ? colors.tint : colors.paper }}
      focusWithinStyle={{ borderColor: colors.purple }}>
      <View style={row}>
        <Text style={{ ...heading, flex: 1 }}>{labels[field]}</Text>
        {conflict() ? <Text style={{ ...caption, color: colors.alert }}>两边都修改了</Text> : null}
      </View>
      <Input testID={field} multiline accessibilityLabel={labels[field]}
        readonly={!editor.state()} autoCorrect={false} autoCapitalize="none"
        value={editor.state()?.text[field] ?? ""}
        placeholder={field === "positive" ? "输入画面、角色和风格…" : "排除的内容…"}
        onChange={({ value }) => editor.input(field, value)}
        onCompositionChange={({ composing }) => editor.compose(field, composing)}
        style={{ flex: 1, minHeight: 32, fontSize: 15, color: colors.ink, lineHeight: 23 }} />
      {conflict() ? <View style={{ gap: 5, flex: 1 }}>
        <Scroll style={{ flex: 1, backgroundColor: colors.wash, borderRadius: 6 }} contentStyle={{padding: 8}}>
          <Text style={{ ...caption, userSelect: "text" }}>{"外部版本：" + (editor.state()!.head[field] || "（空）")}</Text>
        </Scroll>
        <View style={row}>
          <Action label="保留我的" disabled={!editor.ready()} onPress={() => editor.choose(field, "mine")} />
          <Action label="采用外部版本" disabled={!editor.ready()} onPress={() => editor.choose(field, "theirs")} />
        </View>
      </View> : null}
    </View>;
  }

  function illustration() {
    return <View style={{ flex: 1, gap: 10, flexDirection: "row" }}>
      <View style={{ flex: 1, gap: 10, minWidth: 0 }} onLayout={({bounds}) => editorWidth.set(bounds.size.width)}>
        <View style={{ ...panel, flex: image() || compareOpen() ? 5 : 2,
          backgroundColor: "#F4F3FA", justifyContent: "center", alignItems: "center" }}>
          {compareOpen() && editor.state()?.previous ?
            <Scroll style={{ flex: 1, width: "100%" }} contentStyle={{ gap: 10 }}>
              {fields.map(f => <View style={panel}>
                <Text style={caption}>{labels[f]}</Text>
                <Text style={{ ...caption, userSelect: "text" }}>{"修改前  " + (editor.state()?.previous?.[f] || "（空）")}</Text>
                <Text style={{ ...heading, userSelect: "text" }}>{"当前  " + (editor.state()?.text[f] || "（空）")}</Text>
              </View>)}
            </Scroll>
          : image()?.thumbnail ? <Image testID="output-preview" src={image()!.thumbnail!} accessibilityLabel={image()!.title}
              style={{ flex: 1, width: "100%", objectFit: "contain" }} />
          : <View style={{ alignItems: "center", gap: 6 }}>
              <Image src={gallery} style={{width: 32, height: 32}} />
              <Action label="从资产中心选择预览" disabled={editing()} onPress={() => section.set("outputs")} />
            </View>}
        </View>
        <View style={{ ...row, justifyContent: "flex-end" }}>
          <Text style={{ ...caption, flex: 1 }}>{editor.readError() ? "读取中断，正在重连"
            : editor.writeError() || (editor.pending() ? "尚未保存" : "")}</Text>
          {editor.pending() && !editor.state()?.conflicts.length ?
            <Action label="保存" disabled={!editor.ready()} onPress={() => void editor.save()} /> : null}
          <Action icon={compare} label="查看前后差异" selected={compareOpen()} disabled={!editor.state()?.previous}
            onPress={() => compareOpen.update(v => !v)} />
          <Action icon={undo} label="撤销最近的提示词修改" disabled={!editor.clean() || !editor.state()?.head.undoVersion}
            onPress={editor.undo} />
        </View>
        <View style={{ flex: 5, gap: 10, flexDirection: editorWidth() >= 690 ? "row" : "column" }}>
          {prompt("positive")}
          {prompt("negative")}
        </View>
      </View>
      {assistant() ? <View style={{ ...panel, width: 264 }}>
        <Text style={heading}>离线写词</Text>
        <View style={row}>
          <Action label="NovelAI" selected={model() === "novelai"} disabled={editor.busy() || running()}
            onPress={() => model.set("novelai")} />
          <Action label="Anima" selected={model() === "anima"} disabled={editor.busy() || running()}
            onPress={() => model.set("anima")} />
        </View>
        <Input testID="brief" accessibilityLabel="写词要求" multiline value={brief()}
          autoCorrect={false} autoCapitalize="none"
          placeholder={"质量：masterpiece\n画师：\n角色：\n主体：\n标签：\n负面："}
          onCompositionChange={({composing}) => drafting.set(composing)}
          onChange={({value}) => brief.set(value)}
          style={{ flex: 1, fontSize: 14, color: colors.ink, backgroundColor: colors.wash, padding: 10, borderRadius: 7 }} />
        <Action label="填写提示词" primary disabled={!editor.clean() || !brief().trim() || drafting() || running()}
          onPress={() => editor.brief(model(), brief())} />
      </View> : null}
    </View>;
  }

  function body() {
    return <View style={{flex: 1, gap: 10, padding: 12, backgroundColor: "#FAF9FDF5"}}>
      <View style={{...row, gap: 2}}>
        <Action label="插画" selected={section() === "illustration"} disabled={editing()}
          onPress={() => section.set("illustration")} />
        <Action label="漫画" selected={section() === "comic"} disabled={editing()}
          onPress={() => section.set("comic")} />
        <Action label="风格实验室" selected={section() === "style"} disabled={editing()}
          onPress={() => section.set("style")} />
        <Action label="资产中心" selected={section() === "outputs" || section() === "materials"} disabled={editing()}
          onPress={() => section.set("outputs")} />
        <View style={{flex: 1}} />
        <Action label="Agent" selected={assistant() && section() === "illustration"} disabled={editing()}
          onPress={() => { assistant.set(!assistant() || section() !== "illustration"); section.set("illustration"); }} />
      </View>
      {confirmClose() ? <View style={{...row, ...panel}}>
        <Text style={{ ...caption, flex: 1 }}>还有未保存的内容</Text>
        <Action label="继续编辑" onPress={() => confirmClose.set(false)} />
        <Action label="放弃未保存内容并关闭" disabled={editor.busy() || editing() || running()} onPress={close} />
      </View> : null}
      {section() === "illustration" ? illustration() :
        <Catalog studio={props.studio} section={section()} selectSection={section.set}
          preview={item => { image.set(item); result.set(""); compareOpen.set(false); section.set("illustration"); }} />}
      {props.sample ? <View style={{ ...row, paddingHorizontal: 6 }}>
        <Text style={{ ...caption, color: colors.purple }}>离线测试 · 退出清空</Text>
        <Text style={{ ...caption, flex: 1 }}>{running() ? "正在制作测试色卡…" : result()}</Text>
        {section() === "illustration" ?
          <Action label="生成测试色卡" primary disabled={!canSample()} onPress={() => void sampleChart()} />
        : null}
      </View> : null}
    </View>;
  }

  return <Window id="main" title={props.sample ? "绘格 · 临时测试项目" : "绘格"} minSize={{width: 600, height: 560}} restoreBounds
    backdrop="window" closeOnPress={false} onClosePress={() => {
      if (editing() || editor.busy() || editor.pending() || brief().trim() || running()) confirmClose.set(true);
      else close();
    }}>{body}</Window>;
}
