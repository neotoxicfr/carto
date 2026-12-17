import { Panel } from "game/ui/kit";
import { Panel as Other } from "game/panel";
import { Panel as Own } from "#fov/panel";

export function view(): string {
  return Panel() + Own() + Other();
}
