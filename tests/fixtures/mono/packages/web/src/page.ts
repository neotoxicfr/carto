import { pad } from "@acme/util";
import { slug } from "@lib/text";
import leftPad from "left-pad";

export function page(t: string): string {
  return pad(slug(t)) + leftPad(t, 4);
}
