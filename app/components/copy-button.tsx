"use client";
import { useState } from "react";

export function CopyButton({ text, label }: { text: string; label: string }) {
  const [status, setStatus] = useState("");
  return (
    <button className="text-button" type="button" onClick={async () => {
      try {
        await navigator.clipboard.writeText(text);
        setStatus("Copied");
      } catch { setStatus("Select the text to copy manually"); }
      setTimeout(() => setStatus(""), 2500);
    }}>{status || label}</button>
  );
}
