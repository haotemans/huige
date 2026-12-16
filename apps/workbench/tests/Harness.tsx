// The same Workbench component with an isolated native Core. No local profiles,
// mouse input, network calls or writes to the user's gallery.
import { cleanup, mount } from "nsh";
import { Studio } from "huige-native";
import { Workbench } from "../src/Workbench";

const studio = Studio.scratch();

function Fixture() {
  // A real local Agent reads the negative value saved by the GUI, then
  // conditionally writes the positive prompt against its matching revision.
  let active = true;
  async function observe() {
    const state = await studio.snapshot();
    if (!active) return;
    if (state.negative === "雾") {
      await studio.writeBrief(state.version, "novelai", "主体：雪山");
    } else {
      setTimeout(() => void observe(), 70);
    }
  }
  cleanup(() => { active = false; });
  void observe();
  return <Workbench studio={studio} sample />;
}

mount(Fixture);
