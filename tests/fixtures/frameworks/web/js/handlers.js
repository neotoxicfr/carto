export function makeHandlers() {
  return { onCancel: (e) => e, onDone(e) { return e; } };
}
export function wrap() {
  return async function onClickInner(e) { return e; };
}
