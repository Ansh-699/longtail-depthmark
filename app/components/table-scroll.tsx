"use client";
import { useEffect, useRef, useState, type ReactNode } from "react";

/**
 * A table that scrolls sideways inside its frame when it is wider than the
 * page. While columns are out of view to the right the frame's right edge
 * is shaded and carries an arrow (`.table-wrap[data-more]` in globals.css):
 * without it a phone shows a table cut at the edge and nothing says there
 * is more.
 */
export function TableScroll({ label, children }: { label: string; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState(false);
  useEffect(() => {
    const frame = box.current;
    if (!frame) return;
    const check = () => setMore(frame.scrollLeft + frame.clientWidth < frame.scrollWidth - 1);
    check();
    // The frame changes with the window, the table with its rows.
    const watch = new ResizeObserver(check);
    watch.observe(frame);
    if (frame.firstElementChild) watch.observe(frame.firstElementChild);
    frame.addEventListener("scroll", check, { passive: true });
    return () => {
      watch.disconnect();
      frame.removeEventListener("scroll", check);
    };
  }, []);
  return (
    <div className="table-wrap" data-more={more || undefined}>
      <div ref={box} className="table-scroll" role="region" tabIndex={0} aria-label={label}>{children}</div>
    </div>
  );
}
