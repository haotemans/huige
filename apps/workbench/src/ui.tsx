import { Image, Text, type ImageAsset } from "nsh";
import { Button } from "nsh/base";

export const colors = {
  ink: "#292739", muted: "#6A687E", edge: "#E7E5F1", paper: "#FFFFFF",
  purple: "#6858DC", tint: "#EFEAFF", wash: "#F7F6FC", alert: "#925016",
};
export const panel = {
  backgroundColor: colors.paper, borderWidth: 1, borderColor: colors.edge,
  borderRadius: 10, padding: 12, gap: 8,
};
export const row = { flexDirection: "row", alignItems: "center", gap: 6 } as const;
export const caption = { fontSize: 12, color: colors.muted };
export const heading = { fontSize: 14, fontWeight: 600, color: colors.ink };

export function Action(props: {
  label: string; icon?: ImageAsset; selected?: boolean; primary?: boolean;
  disabled?: boolean; onPress: () => void;
}) {
  return <Button
    accessibilityLabel={props.label} tooltip={props.icon ? props.label : undefined}
    selected={props.selected} disabled={props.disabled} onPress={props.onPress}
    style={{ height: 32, minWidth: 32, paddingHorizontal: props.icon ? 6 : 10,
      alignItems: "center", justifyContent: "center", borderRadius: 7, borderWidth: 1,
      borderColor: "transparent", backgroundColor: props.primary ? colors.purple : "transparent" }}
    selectedStyle={{ backgroundColor: colors.tint }}
    focusVisibleStyle={{ borderColor: colors.purple }}
    hoverStyle={{ backgroundColor: props.primary ? "#5342C3" : colors.wash }}
    disabledStyle={{ opacity: 0.42 }}>
    {props.icon ? <Image src={props.icon} style={{ width: 18, height: 18 }} />
      : <Text style={{ fontSize: 13, fontWeight: props.selected ? 600 : 500,
        color: props.primary ? colors.paper : props.selected ? colors.purple : colors.ink }}>{props.label}</Text>}
  </Button>;
}
