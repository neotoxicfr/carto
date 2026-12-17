import * as ts from "typescript";
class Cmds {
  @command("git.fetch", { repository: true })
  async fetchAll(r: string) { return r; }
  @memoize
  unusedCached() { return 1; }
  unusedPlain() { return 2; }
}
export function load(task: any) {
  task.onPassword = (cb: any) => cb();
}
function Old() {}
Old.prototype.unusedProto = function () {};
export const x = new Old();
