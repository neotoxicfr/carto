// @flow
type Opts = {| size: number |};
export function typed(x: number, o: ?Opts): number { return helperFlow(x); }
function helperFlow(y: number): number { return y; }
