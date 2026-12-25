"use client";
/**
 * The landing page's scroll: words light up as they are read, then the mark opens onto the hero. Without script, with
 * reduced motion and in print the whole text is lit and the hero simply follows it.
 */
import { useEffect, useRef, type ReactNode } from "react";
import { silkSplit, smooth } from "./silk-split";

const clamp = (value: number) => Math.max(0, Math.min(1, value));

export function Letter({ children }: { children: ReactNode }) {
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const words = root.current!.querySelectorAll<HTMLElement>("[data-word]");
    const portal = root.current!.querySelector<HTMLElement>("[data-portal]")!;
    const story = portal.previousElementSibling as HTMLElement;
    const stage = portal.firstElementChild as HTMLElement;
    const bands = portal.querySelectorAll<SVGPathElement>("[data-bands] path");
    const hero = portal.querySelector("section")!;
    const content = hero.firstElementChild as HTMLElement;
    const art = hero.querySelector<HTMLElement>("[data-art]")!;
    const [first, second, ...rest] = hero.querySelectorAll<HTMLElement>("[data-show]");
    const motion = window.matchMedia("(prefers-reduced-motion: reduce), print");
    const blend = 4;
    let frame = 0, lastCursor = 0, lastEntry = -1, lift = 0;

    function reveal(entry: number, split: number, offset: number) {
      const clear = split >= .84; // Both ribbons are beyond the corners.
      if (clear) hero.style.clipPath = "";
      else {
        // Match the paragraph's velocity at the sticky boundary, then settle at the centre.
        const travel = Math.min(1, entry / .2);
        const height = stage.clientHeight;
        const cy = height / 2 + (height * .2 + offset) * (1 - travel) ** 2 * (1 + .2 * travel);
        hero.style.clipPath = `path("${silkSplit(bands, stage.clientWidth, height, cy, split)}")`;
      }
      portal.toggleAttribute("data-split", clear);
      story.style.opacity = entry === 1 ? "" : String(1 - smooth(entry, .157, .306));
      const cover = smooth(entry, .211, .349) - smooth(entry, .822, .968);
      stage.style.backgroundColor = cover ? `color-mix(in srgb, var(--surface) ${cover * 100}%, transparent)` : "";
      portal.toggleAttribute("data-cover", cover >= .5);
      portal.toggleAttribute("data-open", entry >= .968);
      const raised = 1 - smooth(entry, .495, .853);
      art.style.transform = raised ? `translateY(${-lift * raised}px) scale(${1 + .19 * raised})` : "";
      first!.style.setProperty("--show", String(smooth(entry, .646, .849)));
      second!.style.setProperty("--show", String(smooth(entry, .681, .881)));
      rest.forEach(item => item.style.setProperty("--show", String(smooth(entry, .822, .96))));
    }

    function paint() {
      frame = 0;
      const { top, height } = portal.getBoundingClientRect();
      const viewport = window.innerHeight;
      // Even on a display tall enough to fit the whole letter, start with the closed mark.
      const origin = top + window.scrollY;
      const offset = Math.min(0, origin);
      const entry = motion.matches ? 1 : clamp((offset - top) / Math.max(1, height - viewport + offset));
      if (entry !== lastEntry) reveal(entry, clamp((entry - .043) / .784), offset);
      lastEntry = entry;

      // Revisit only words crossed since the last frame, including the ones fading in.
      const distance = origin - viewport * .12;
      const reading = motion.matches || distance <= 0 ? 1 : clamp(window.scrollY / distance);
      const cursor = reading * (words.length + blend);
      if (cursor === lastCursor) return;
      const from = Math.max(0, Math.floor(Math.min(cursor, lastCursor)) - blend);
      const to = Math.min(words.length, Math.max(cursor, lastCursor));
      for (let i = from; i < to; i++) words[i]!.style.setProperty("--ink", smooth(cursor, i, i + blend).toFixed(3));
      lastCursor = cursor;
    }
    const schedule = () => { frame ||= requestAnimationFrame(paint); };

    // Centre the print in the opening; its resting place is measured only on resize.
    const resize = new ResizeObserver(() => {
      lift = (content.offsetHeight - art.offsetHeight) / 2 - parseFloat(getComputedStyle(content).paddingBottom);
      lastEntry = -1;
      schedule();
    });
    resize.observe(root.current!);
    resize.observe(content);
    motion.addEventListener("change", schedule);
    window.addEventListener("scroll", schedule, { passive: true });
    window.addEventListener("resize", schedule);
    paint();
    return () => {
      resize.disconnect();
      motion.removeEventListener("change", schedule);
      window.removeEventListener("scroll", schedule);
      window.removeEventListener("resize", schedule);
      cancelAnimationFrame(frame);
    };
  }, []);
  return <div ref={root}>{children}</div>;
}
