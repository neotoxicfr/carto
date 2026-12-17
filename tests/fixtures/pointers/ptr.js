function onOpen() {}
function onClose() {}

export function events() {
  const open = onOpen;
  return [open, onClose];
}
