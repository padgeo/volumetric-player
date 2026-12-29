const TURN = 0.008; // radians per pixel
const KEYS = { ArrowLeft: [-0.12, 0], ArrowRight: [0.12, 0], ArrowUp: [0, 0.12], ArrowDown: [0, -0.12] };

/** Lets people look around with a mouse, touch or the keyboard. `onUse` runs whenever they do. */
export function addOrbit(canvas, player, onUse) {
  const pointers = new Map();
  const spread = () => {
    const [a, b] = [...pointers.values()];
    return Math.hypot(a.x - b.x, a.y - b.y);
  };

  canvas.addEventListener('pointerdown', e => {
    if (e.button !== 0) return;
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    // Keeps the drag going outside the canvas. It fails for a pointer that is already gone.
    try { canvas.setPointerCapture(e.pointerId); } catch {}
    onUse();
  });
  canvas.addEventListener('pointermove', e => {
    const last = pointers.get(e.pointerId);
    if (!last) return;
    const before = pointers.size === 2 ? spread() : 0;
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (pointers.size === 1) player.orbit((last.x - e.clientX) * TURN, (e.clientY - last.y) * TURN);
    else if (before > 0) player.zoom(spread() / before);
  });
  for (const type of ['pointerup', 'pointercancel']) canvas.addEventListener(type, e => pointers.delete(e.pointerId));

  canvas.addEventListener('wheel', e => {
    e.preventDefault();
    const pixels = e.deltaY * [1, 16, 400][e.deltaMode];
    // Pinching a trackpad arrives as a wheel with ctrl held, in much smaller steps.
    player.zoom(Math.exp(-pixels * (e.ctrlKey ? 0.01 : 0.0015)));
    onUse();
  }, { passive: false });

  canvas.addEventListener('keydown', e => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (KEYS[e.key]) player.orbit(...KEYS[e.key]);
    else if (e.key === '+' || e.key === '=') player.zoom(1.15);
    else if (e.key === '-') player.zoom(1 / 1.15);
    else return;
    e.preventDefault();
    onUse();
  });
}
