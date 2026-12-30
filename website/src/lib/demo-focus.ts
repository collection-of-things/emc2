/* Scrolling can leave focus inside a demo that is no longer on screen. */
export function targetsVisibleDemo(target: EventTarget | null, selector: string) {
  const demo = target instanceof Element ? target.closest(selector) : null;
  if (!demo) return false;
  const rect = demo.getBoundingClientRect();
  return rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth;
}
