"use client";

import { useEffect, useRef, useState } from "react";
import { type Sector, title } from "../lib/landscape";
import { pct } from "../lib/format";

type SurfaceProps = {
  sectors: Sector[];
  selected: number;
  select: (index: number) => void;
};

// The three ridgelines are a visual key for the sector selectors. The numeric
// share for each sector is printed on the marker, not read off the illustration.
// Grid coordinates followed by fixed screen coordinates for stable hit targets.
const locations = [[0.26, 0.39, 0.18, 0.31], [0.50, 0.72, 0.50, 0.16], [0.76, 0.47, 0.82, 0.27]] as const;
const position = (i: number, count: number) => locations[count === 1 ? 1 : count === 2 ? i * 2 : i];

export function DepthSurface({ sectors, selected, select }: SurfaceProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const active = useRef(selected);
  const [playing, setPlaying] = useState(false);
  const running = useRef(false);
  const refresh = useRef<() => void>(() => {});

  useEffect(() => {
    active.current = selected;
    refresh.current();
  }, [selected]);

  useEffect(() => {
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    const sync = () => setPlaying(!media.matches);
    sync();
    media.addEventListener("change", sync);
    return () => media.removeEventListener("change", sync);
  }, []);

  useEffect(() => {
    running.current = playing;
    refresh.current();
  }, [playing]);

  useEffect(() => {
    const element = canvas.current;
    const ctx = element?.getContext("2d");
    if (!element || !ctx) return;
    const frame = element.parentElement!;
    let visible = false, width = 1, height = 1, raf = 0;
    let x = 0, y = 0, targetX = 0, targetY = 0, last = 0, phase = 0;
    const strength = sectors.map((_, i) => Number(i === active.current));
    const scale = Math.max(...sectors.map((s) => s.sellableShare || 0), 1e-8);
    const heights = sectors.map((s) => Math.max(0, (s.sellableShare || 0) / scale));
    const spot = sectors.map((_, i) => position(i, sectors.length));
    function createMesh(compact: boolean) {
      const rows = compact ? 32 : 48, cols = compact ? 72 : 108;
      const sx = new Float32Array((cols + 1) * (rows + 1));
      const sy = new Float32Array(sx.length);
      const horizon = new Float32Array(cols + 1);
      const influence = sectors.map(() => new Float32Array(sx.length));
      // Gaussian envelopes are static in object space. Calculate them once.
      for (let j = 0; j <= rows; j++) {
        for (let i = 0; i <= cols; i++) {
          const k = j * (cols + 1) + i;
          spot.forEach(([u, v], n) => {
            const dx = (i / cols - u) * 7;
            const dz = (j / rows - v) * 4.8;
            influence[n][k] = Math.exp(-dx * dx - dz * dz);
          });
        }
      }
      return { compact, rows, cols, sx, sy, horizon, influence };
    }
    let mesh: ReturnType<typeof createMesh>;
    let line: CanvasGradient, water: CanvasGradient;

    function schedule() {
      if (visible && !document.hidden && !raf) raf = requestAnimationFrame(draw);
    }
    const draw = (now: number) => {
      raf = 0;
      if (!mesh || !visible || document.hidden) return;
      const { rows, cols, sx, sy, horizon, influence } = mesh;
      const dt = Math.min(0.05, (now - last) / 1000);
      last = now;
      const ease = running.current ? 1 - Math.exp(-dt * 5) : 1;
      if (running.current) {
        phase += dt * 0.62;
        x += (targetX - x) * ease;
        y += (targetY - y) * ease;
      }
      strength.forEach((value, i) => {
        strength[i] += (Number(i === active.current) - value) * ease;
      });
      const yaw = x * 0.14 + Math.sin(phase * 0.5) * 0.035;
      const pitch = y * 0.035;
      const sin = Math.sin(yaw), cos = Math.cos(yaw);
      const lift = heights.map((h, n) => 0.075 + 0.095 * h + strength[n] * 0.078);
      horizon.fill(height);
      for (let j = 0; j <= rows; j++) {
        const v = j / rows;
        const a = v * 6 + phase;
        for (let i = 0; i <= cols; i++) {
          const u = i / cols;
          const k = j * (cols + 1) + i;
          const dx = (u - 0.5) * 1.25;
          const dz = (v - 0.5) * 0.65;
          const z = dx * sin + dz * cos;
          const perspective = 1 / (1 + z * 0.62);
          let elevation = 0.06 * Math.sin(u * 10 + a * 0.71) +
            0.049 * Math.cos(u * 18 - v * 8 + phase * 0.82) +
            0.021 * Math.sin(u * 32 + v * 8 - phase) + 0.014 * Math.sin(u * 10 - v * 14 + phase);
          for (let n = 0; n < lift.length; n++) elevation += lift[n] * influence[n][k];
          sx[k] = width * (0.5 + (dx * cos - dz * sin) * perspective);
          sy[k] = height * (0.735 + (-z * (0.86 + pitch) - elevation) * perspective);
          horizon[i] = Math.min(horizon[i], sy[k]);
        }
      }
      ctx.clearRect(0, 0, width, height);
      // One silhouette fill, then two batched line passes. Painting every
      // transparent layer down to the horizon can saturate software renderers.
      ctx.beginPath();
      const far = rows * (cols + 1);
      ctx.moveTo(0, height);
      for (let i = 0; i <= cols; i++) ctx.lineTo(sx[far + i], horizon[i]);
      ctx.lineTo(width, height);
      ctx.fillStyle = water;
      ctx.globalAlpha = 0.58;
      ctx.fill();
      ctx.strokeStyle = line;
      for (const major of [false, true]) {
        ctx.beginPath();
        for (let j = rows; j >= 0; j--) {
          if ((j % 8 === 0) !== major) continue;
          const start = j * (cols + 1);
          ctx.moveTo(sx[start], sy[start]);
          for (let i = start + 1; i <= start + cols; i++) ctx.lineTo(sx[i], sy[i]);
        }
        ctx.lineWidth = major ? 1.15 : 0.76;
        ctx.globalAlpha = major ? 0.84 : 0.56;
        ctx.stroke();
      }
      ctx.globalCompositeOperation = "lighter";
      ctx.lineWidth = 0.7;
      ctx.strokeStyle = line;
      ctx.globalAlpha = 0.32;
      ctx.beginPath();
      for (let i = 0; i <= cols; i += 2) {
        ctx.moveTo(sx[i], sy[i]);
        for (let k = i + cols + 1; k < sx.length; k += cols + 1) ctx.lineTo(sx[k], sy[k]);
      }
      ctx.stroke();
      ctx.fillStyle = "#9adfff";
      for (let i = 0; i < sx.length; i += 2) {
        const glint = (i * 89 % 331);
        if (glint < 49) {
          ctx.globalAlpha = 0.5 + 0.35 * Math.sin(glint + phase * 3);
          ctx.fillRect(sx[i] - 0.7, sy[i] - 0.7, 1.4, 1.4);
        }
      }
      ctx.globalCompositeOperation = "source-over";
      ctx.globalAlpha = 1;
      spot.forEach(([u, v, left, top], n) => {
        const k = Math.round(v * rows) * (cols + 1) + Math.round(u * cols);
        const px = sx[k], py = Math.max(sy[k], height * top + 36);
        ctx.beginPath();
        ctx.moveTo(left * width, top * height);
        ctx.lineTo(px, py);
        ctx.lineWidth = 1;
        ctx.strokeStyle = n === active.current ? "#a0efff" : "#87b5edc9";
        ctx.stroke();
        ctx.fillStyle = "#abddff4f";
        ctx.beginPath();
        ctx.arc(px, py, 7 + strength[n] * 2, 0, Math.PI * 2);
        ctx.fill();
        ctx.fillStyle = "#efffff";
        ctx.beginPath();
        ctx.arc(px, py, 3.2, 0, Math.PI * 2);
        ctx.fill();
      });
      if (running.current) schedule();
    };
    refresh.current = schedule;
    const resize = new ResizeObserver(() => {
      width = element.clientWidth;
      height = element.clientHeight;
      const dpr = Math.min(devicePixelRatio, 1.5);
      element.width = Math.round(width * dpr);
      element.height = Math.round(height * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      const compact = width < 500;
      if (mesh?.compact !== compact) mesh = createMesh(compact);
      line = ctx.createLinearGradient(0, 0, width, 0);
      line.addColorStop(0, "#2865ff");
      line.addColorStop(0.27, "#69eaff");
      line.addColorStop(0.54, "#669fff");
      line.addColorStop(0.82, "#a890ff");
      line.addColorStop(1, "#5450fc");
      water = ctx.createLinearGradient(0, 0, 0, height);
      water.addColorStop(0.25, "#153aae");
      water.addColorStop(0.7, "#091d5a");
      water.addColorStop(1, "#070c1b");
      // Resizing clears the bitmap. Repaint before the browser presents this frame.
      cancelAnimationFrame(raf);
      draw(performance.now());
    });
    const observer = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      schedule();
    });
    const pointer = (e: PointerEvent) => {
      const box = frame.getBoundingClientRect();
      targetX = (e.clientX - box.left) / width - 0.5;
      targetY = (e.clientY - box.top) / height - 0.5;
    };
    const reset = () => { targetX = 0; targetY = 0; };
    frame.addEventListener("pointermove", pointer);
    frame.addEventListener("pointerleave", reset);
    document.addEventListener("visibilitychange", schedule);
    resize.observe(element);
    observer.observe(frame);
    return () => {
      refresh.current = () => {};
      cancelAnimationFrame(raf);
      frame.removeEventListener("pointermove", pointer);
      frame.removeEventListener("pointerleave", reset);
      document.removeEventListener("visibilitychange", schedule);
      resize.disconnect();
      observer.disconnect();
    };
  }, [sectors]);

  return (
    <div className="surface" role="group" aria-label="Select a sector by sellable share">
      <canvas ref={canvas} aria-hidden="true"/>
      {sectors.map((sector, i) => (
        <button className="marker" style={{
          left: position(i, sectors.length)[2] * 100 + "%",
          top: position(i, sectors.length)[3] * 100 + "%",
        }}
          key={sector.id} type="button" aria-pressed={selected === i}
          onClick={() => select(i)} aria-controls="comparison">
          <span>{title(sector.name)}</span>
          <b>{pct(sector.sellableShare)}</b>
        </button>
      ))}
      <div className="surface-controls">
        <span>Sellable share</span>
        <button type="button" aria-label={playing ? "Pause motion" : "Play motion"} onClick={() => setPlaying(!playing)}>
          <svg width="12" height="12" viewBox="0 0 12 12" fill="currentColor" aria-hidden="true">
            <path d={playing ? "M2 1h3v10H2zm5 0h3v10H7z" : "M2 1v10l9-5z"}/>
          </svg>
        </button>
      </div>
    </div>
  );
}
