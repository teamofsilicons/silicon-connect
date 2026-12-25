export function smooth(t: number, start: number, end: number) {
  const x = Math.max(0, Math.min(1, (t - start) / (end - start)));
  return x * x * (3 - 2 * x);
}

/** The mark stretches, bows out at the waist, then parts to uncover the hero. Drawn first for Silicon Accounts. */
export function silkSplit(bands: NodeListOf<SVGPathElement>, width: number, height: number, cy: number, t: number) {
  const dot = Math.max(7.2, Math.min(10.6, width * .0108));
  const stretch = smooth(t, 0, .478);
  const open = smooth(t, .233, .923);
  const length = dot * 1.08 + height * .82 * stretch ** 1.8;
  const thickness = Math.min(length - dot * .2, dot * .74 + width * .206 * smooth(t, .014, .526) ** 1.53);
  const cap = dot * .15 + width * .52 * open ** 2;
  const bow = width * .227 * smooth(t, .201, .726);
  const tilt = Math.sin(Math.PI * open) * width * .048;

  // A single closed contour per color keeps both halves joined at every scale.
  function contour(u: number) {
    const radius = thickness * u + dot * .19;
    const half = length - (1 - u) * thickness * (1 - stretch);
    const bend = bow * (1 - .31 * u);
    function side(sign: number) {
      const r = sign * radius;
      const y = sign * (half - radius);
      const x = sign * bend;
      return `c${r * .77} 0 ${r} ${r * .23} ${r} ${r}`
        + `c0 ${y * .44} ${x - sign * tilt} ${y * .47} ${x} ${y}`
        + `s${-x} ${y * .56} ${-x} ${y}`
        + `c0 ${r * .77} ${-r * .23} ${r} ${-r} ${r}h${-2 * sign * cap}`;
    }
    return `M${width / 2 + cap} ${cy - half}${side(1)}${side(-1)}Z`;
  }

  bands.forEach((band, index) => band.setAttribute("d", contour(1 - index / bands.length)));
  return contour(0);
}
