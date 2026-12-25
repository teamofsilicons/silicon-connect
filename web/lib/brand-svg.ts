/** The app's mark (components/brand.tsx) as an SVG document: the browser icon, the home-screen icon and the social image. */
export const markSvg = (background = "#E3E3E3") =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="${background}"/><g transform="translate(12 24.14) scale(1.4286)" fill="#181818"><rect width="11" height="11" rx="1.6"/><rect x="10" y="4" width="8" height="3"/><circle cx="22.5" cy="5.5" r="5.5"/></g></svg>`;

export const svgDataUri = (svg: string) => `data:image/svg+xml;base64,${Buffer.from(svg, "utf8").toString("base64")}`;
