import { effect, Image, Scroll, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import type { Card, Shelf, Studio } from "huige-native";
import { Action, caption, colors, heading, panel, row } from "./ui";

export type Section = "illustration" | "comic" | "style" | "outputs" | "materials";

export function Catalog(props: {
  studio: Studio; section: Section; selectSection: (section: Section) => void;
  preview: (item: Card) => void;
}) {
  const assets = () => props.section === "outputs" || props.section === "materials";
  const search = signal("");
  const offset = signal(0);
  const page = signal<Shelf | null>(null);
  const message = signal("");
  const refresh = signal(0);
  const reset = () => { search.set(""); offset.set(0); };
  effect(() => { void props.section; reset(); });
  effect(() => {
    const section = props.section;
    const query = search();
    const start = offset();
    refresh();
    let active = true;
    page.set(null);
    message.set("读取中…");
    const timer = setTimeout(() => {
      void props.studio.shelf(section, query, start).then(data => {
        if (!active) return;
        page.set(data);
        message.set(data.cards.length ? "" : query ? "没有匹配的内容"
          : section === "comic" ? "还没有分镜" : "还没有图片");
      }).catch(() => { if (active) message.set("读取失败，原文件未改动"); });
    }, 180);
    return () => { active = false; clearTimeout(timer); };
  });

  return <View style={{ ...panel, flex: 1 }}>
    <View style={row}>
      {assets() ? <View style={row}>
        <Action label="生成图片" selected={props.section === "outputs"} onPress={() => props.selectSection("outputs")} />
        <Action label="参考素材" selected={props.section === "materials"} onPress={() => props.selectSection("materials")} />
      </View> : <Text style={heading}>{props.section === "comic" ? "分镜备注" : "画师串"}</Text>}
      <Input accessibilityLabel="筛选" placeholder="筛选" value={search()} style={{ flex: 1, height: 34,
        paddingHorizontal: 10, backgroundColor: colors.wash, borderRadius: 7, color: colors.ink }}
        onChange={({value}) => { search.set(value); offset.set(0); }} />
      <Action label="重新读取" onPress={() => refresh.update(n => n + 1)} />
    </View>
    <Scroll style={{ flex: 1 }} contentStyle={{ gap: 10, padding: 2 }}>
      {message() ? <Text style={caption}>{message()}</Text> : null}
      {page()?.cards.map(item => <View style={{ ...row, ...panel }}>
        {item.thumbnail ? <Image src={item.thumbnail} style={{ width: 76, height: 76, objectFit: "contain" }} /> : null}
        <View style={{ flex: 1, gap: 5 }}>
          <Text style={caption}>{item.title}</Text>
          <Text style={{ userSelect: "text", color: colors.ink, fontSize: 14 }}>{item.detail || "未写备注"}</Text>
        </View>
        {item.thumbnail ? <Action label="预览" onPress={() => props.preview(item)} /> : null}
      </View>)}
    </Scroll>
    <View style={row}>
      <Text style={{...caption, flex: 1}}>{page()?.skipped ? "无法读取 " + page()!.skipped + " 项" : ""}</Text>
      <Action label="上一页" disabled={!offset()} onPress={() => offset.update(n => Math.max(0, n - 12))} />
      <Text style={caption}>{String(1 + offset() / 12)}</Text>
      <Action label="下一页" disabled={!page()?.more} onPress={() => offset.update(n => n + 12)} />
    </View>
  </View>;
}
