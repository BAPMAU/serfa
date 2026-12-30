// The contrast of each text of a page with what is painted behind it, as WCAG 2 computes it, lowest first.
// AA asks 4.5 of a text of ordinary size; a disabled control is exempt.
export const contrasts = page => page.evaluate(() => {
  const rgba = css => { const [r, g, b, a = 1] = css.match(/[\d.]+/g).map(Number); return [r, g, b, a]; };
  const over = ([r, g, b, a], under) => [r, g, b].map((c, i) => c * a + under[i] * (1 - a));
  const luminance = c => c.map(v => v / 255).map(v => v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4)
    .reduce((sum, v, i) => sum + v * [.2126, .7152, .0722][i], 0);
  const behind = n => n ? over(rgba(getComputedStyle(n).backgroundColor), behind(n.parentElement)) : [255, 255, 255];
  const opacity = n => n ? getComputedStyle(n).opacity * opacity(n.parentElement) : 1;
  const measure = (n, text, color) => {
    const back = behind(n), [r, g, b, a] = rgba(color);
    const [light, dark] = [back, over([r, g, b, a * opacity(n)], back)].map(luminance).sort((a, b) => b - a);
    return { text: text.trim().slice(0, 60), ratio: Math.floor((light + .05) / (dark + .05) * 100) / 100 };
  };
  const found = [];
  for (const n of document.body.querySelectorAll('*')) {
    if (n.closest('script, style, svg, :disabled') || !n.checkVisibility({ visibilityProperty: true, opacityProperty: true })) continue;
    const own = [...n.childNodes].filter(c => c.nodeType === Node.TEXT_NODE).map(c => c.data).join('');
    if (own.trim() && !n.matches('textarea')) found.push(measure(n, own, getComputedStyle(n).color));
    if (n.value && n.matches('textarea, input:not([type=radio], [type=checkbox])')) found.push(measure(n, n.value, getComputedStyle(n).color));
    else if (n.placeholder) found.push(measure(n, n.placeholder, getComputedStyle(n, '::placeholder').color));
  }
  return found.sort((a, b) => a.ratio - b.ratio);
});
export const pale = async page => (await contrasts(page)).filter(c => c.ratio < 4.5);
