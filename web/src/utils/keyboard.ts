export function isComposingKey(event: Pick<KeyboardEvent, 'isComposing' | 'keyCode'>): boolean {
  // Some IMEs still report 229 when the commit key has isComposing set to false.
  return event.isComposing || event.keyCode === 229;
}
