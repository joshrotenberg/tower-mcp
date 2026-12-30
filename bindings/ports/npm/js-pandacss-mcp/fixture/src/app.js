import { css } from "../styled-system/css";
import { box } from "../styled-system/patterns";
import { button } from "../styled-system/recipes";

export const title = css({ color: "brand", fontSize: "2xl", animation: "wiggle 1s" });
export const layout = box({ pad: "4px" });
export const action = button({ size: "lg" });
