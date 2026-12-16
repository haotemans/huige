import { mount } from "nsh";
import { Studio } from "huige-native";
import { Workbench } from "./src/Workbench";

const sample = Studio.offlineSampleEnabled();
const studio = sample ? Studio.scratch() : new Studio();
mount(() => <Workbench studio={studio} sample={sample} />);
