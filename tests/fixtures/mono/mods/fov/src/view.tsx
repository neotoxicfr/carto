import { Panel } from "game/ui/kit";
import { Panel as Own } from "#fov/panel";

export function view(): string {
  return Panel() + Own();
}
