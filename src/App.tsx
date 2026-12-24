import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Markdown } from "./Markdown";
import "./App.css";

type ToolContext =
  | { kind: "command"; command_line: string; summary?: string }
  | { kind: "write_file"; path: string; content: string; overwrite: boolean }
  | {
      kind: "edit_file";
      path: string;
      target?: string;
      replacement?: string;
      edits_json?: unknown;
    }
  | { kind: "ask_question"; questions: string[] };

type CardView =
  | {
      kind: "approval";
      request_id: string;
      conversation_id: string;
      cwd: string;
      tool_name: string;
      context: ToolContext;
      model_name?: string;
      created_at_ms: number;
      can_open_terminal: boolean;
    }
  | {
      kind: "completion";
      request_id: string;
      conversation_id: string;
      cwd: string;
      last_user_input?: string;
      final_output?: string;
      termination_reason?: string;
      created_at_ms: number;
      can_open_terminal: boolean;
    };

type UpdateInfo = {
  version: string;
  release_url: string;
  windows_asset_url?: string | null;
};

const APPROVE_COOLDOWN_MS = 600;
const STACK_PEEK_PX = 40;
const BASE_Z_INDEX = 1000;

const BG_THEMES = [
  { hex: "#272E3C", name: "Slate Blue-Gray" },
  { hex: "#1C1C1E", name: "Near Black" },
  { hex: "#2C2C2E", name: "Dark Gray" },
  { hex: "#000000", name: "Pure Black" },
  { hex: "#16222E", name: "Dark Blue" },
  { hex: "#14261C", name: "Dark Green" },
  { hex: "#2A1730", name: "Dark Purple" },
  { hex: "#2E1D14", name: "Dark Amber" },
  { hex: "#0F2529", name: "Dark Teal" },
];

function formatTitle(raw: string): string {
  return raw
    .replace(/[-_]+/g, " ")
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1).toLowerCase())
    .join(" ");
}

function projectLabel(cwd: string): string {
  const parts = cwd.replace(/\\/g, "/").split("/").filter(Boolean);
  return parts[parts.length - 1] || cwd || "session";
}

function shortSession(id: string): string {
  return id ? id.slice(0, 8) : "unknown";
}

function playChime(kind: "approval" | "completion") {
  try {
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return;
    const ctx = new AudioCtx();
    const now = ctx.currentTime;
    const freqs = kind === "approval" ? [587.33, 783.99] : [523.25, 659.25, 783.99];

    freqs.forEach((freq, i) => {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = "sine";
      osc.frequency.setValueAtTime(freq, now + i * 0.08);
      gain.gain.setValueAtTime(0.0001, now + i * 0.08);
      gain.gain.exponentialRampToValueAtTime(0.08, now + i * 0.08 + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + i * 0.08 + 0.22);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(now + i * 0.08);
      osc.stop(now + i * 0.08 + 0.24);
    });
  } catch {
    // Ignore audio errors if blocked by WebView policy.
  }
}

function SpeakerIcon({ muted }: { muted: boolean }) {
  return muted ? (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
      <line x1="23" y1="9" x2="17" y2="15" />
      <line x1="17" y1="9" x2="23" y2="15" />
    </svg>
  ) : (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
      <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
      <path d="M19.07 4.93a10 10 0 0 1 0 14.14" />
    </svg>
  );
}

function ApprovalCard({
  card,
  onResolve,
}: {
  card: Extract<CardView, { kind: "approval" }>;
  onResolve: (requestId: string, action: "approve" | "open_terminal" | "cancel") => void;
}) {
  const [armed, setArmed] = useState(false);

  useEffect(() => {
    setArmed(false);
    const timer = window.setTimeout(() => setArmed(true), APPROVE_COOLDOWN_MS);
    return () => window.clearTimeout(timer);
  }, [card.request_id]);

  return (
    <article className="card card--approval">
      <header className="card__header">
        <span className="badge badge--approval">{formatTitle(card.tool_name)}</span>
        <span className="meta" title={card.cwd}>
          {projectLabel(card.cwd)} · {shortSession(card.conversation_id)}
        </span>
      </header>

      <div className="card__body">
        {card.context.kind === "command" && (
          <>
            {card.context.summary && (
              <div className="card__summary">{card.context.summary}</div>
            )}
            <pre className="code-block">{card.context.command_line}</pre>
          </>
        )}

        {card.context.kind === "write_file" && (
          <>
            <div className="file-path" title={card.context.path}>
              {card.context.path}
            </div>
            <pre className="code-block">{card.context.content}</pre>
          </>
        )}

        {card.context.kind === "edit_file" && (
          <>
            <div className="file-path" title={card.context.path}>
              {card.context.path}
            </div>
            {card.context.target !== undefined && (
              <pre className="code-block code-block--diff">
                - {card.context.target}
                {"\n"}+ {card.context.replacement ?? ""}
              </pre>
            )}
            {card.context.edits_json !== undefined && (
              <pre className="code-block">
                {JSON.stringify(card.context.edits_json, null, 2)}
              </pre>
            )}
          </>
        )}

        {card.context.kind === "ask_question" && (
          <div className="card__summary card__summary--scrollable">
            {card.context.questions.length > 0
              ? card.context.questions.map((q, i, arr) => (
                  <div key={i} className="question-item">
                    {arr.length > 1 ? `${i + 1}. ${q}` : q}
                  </div>
                ))
              : "Antigravity is asking a question in the terminal."}
          </div>
        )}
      </div>

      <footer className="card__actions">
        {card.context.kind !== "ask_question" && (
          <button
            className="btn btn--approve"
            disabled={!armed}
            onClick={() => onResolve(card.request_id, "approve")}
            title={armed ? "Approve this request once" : "Wait a moment..."}
          >
            Approve
          </button>
        )}
        {card.can_open_terminal && (
          <button
            className="btn btn--secondary"
            onClick={() => onResolve(card.request_id, "open_terminal")}
          >
            Open terminal
          </button>
        )}
        <button
          className="btn btn--ghost"
          onClick={() => onResolve(card.request_id, "cancel")}
          title="Dismiss popup and leave prompt in terminal"
        >
          {card.context.kind === "ask_question" ? "Dismiss" : "Later"}
        </button>
      </footer>
    </article>
  );
}

function CompletionCard({
  card,
  onDismiss,
  onOpenTerminal,
}: {
  card: Extract<CardView, { kind: "completion" }>;
  onDismiss: (requestId: string) => void;
  onOpenTerminal: (requestId: string) => void;
}) {
  return (
    <article className="card card--completion">
      <header className="card__header">
        <span className="badge badge--completion">{formatTitle("Turn finished")}</span>
        <span className="meta" title={card.cwd}>
          {projectLabel(card.cwd)} · {shortSession(card.conversation_id)}
        </span>
      </header>
      <div className="card__body">
        <div className="card__summary card__summary--scrollable">
          <Markdown
            text={card.final_output || card.last_user_input || "Antigravity finished its turn."}
          />
        </div>
      </div>
      <footer className="card__actions">
        {card.can_open_terminal && (
          <button
            className="btn btn--secondary"
            onClick={() => onOpenTerminal(card.request_id)}
          >
            Open terminal
          </button>
        )}
        <button
          className="btn btn--ghost"
          onClick={() => onDismiss(card.request_id)}
        >
          Dismiss
        </button>
      </footer>
    </article>
  );
}

export function App() {
  const [cards, setCards] = useState<CardView[]>([]);
  const [frontHeight, setFrontHeight] = useState<number>(0);
  const [availableUpdate, setAvailableUpdate] = useState<UpdateInfo | null>(null);
  const [updating, setUpdating] = useState<boolean>(false);
  const [soundEnabled, setSoundEnabled] = useState<boolean>(() => {
    return localStorage.getItem("agy-pop:sound-enabled") !== "false";
  });
  const [themeIndex, setThemeIndex] = useState<number>(() => {
    const saved = Number(localStorage.getItem("agy-pop:bg-color-index"));
    return Number.isFinite(saved) && saved >= 0 && saved < BG_THEMES.length ? saved : 0;
  });

  const soundRef = useRef(soundEnabled);
  soundRef.current = soundEnabled;
  const seenIdsRef = useRef<Set<string>>(new Set());
  const overlayRef = useRef<HTMLDivElement | null>(null);
  const frontCardRef = useRef<HTMLDivElement | null>(null);
  const frontCardId = cards[0]?.request_id ?? null;

  useEffect(() => {
    const el = frontCardRef.current;
    if (!el || !frontCardId) {
      setFrontHeight(0);
      return;
    }

    const measure = () => {
      const nextHeight = Math.ceil(el.getBoundingClientRect().height);
      if (nextHeight > 0) {
        setFrontHeight(nextHeight);
      }
    };

    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [frontCardId]);

  useEffect(() => {
    const root = overlayRef.current;
    if (!root) return;

    let rafId: number | null = null;

    const sendRegion = () => {
      rafId = null;
      if (cards.length === 0) {
        invoke("set_window_region", { rects: [] }).catch(() => {});
        return;
      }

      const dpr = window.devicePixelRatio || 1;
      const nodes = root.querySelectorAll<HTMLElement>(
        ".card-slot, .round-btn, .update-pill",
      );
      const rects = Array.from(nodes)
        .map((node) => {
          const r = node.getBoundingClientRect();
          if (r.width <= 0 || r.height <= 0) return null;
          const isControl =
            node.classList.contains("round-btn") ||
            node.classList.contains("update-pill");
          const pad = isControl ? 1 : 0;
          const x = Math.floor((r.left - pad) * dpr);
          const y = Math.floor((r.top - pad) * dpr);
          const width = Math.ceil((r.width + pad * 2) * dpr);
          const height = Math.ceil((r.height + pad * 2) * dpr);
          const radius = isControl
            ? Math.ceil(Math.min(width, height) / 2)
            : Math.round(12 * dpr);
          return { x, y, width, height, radius };
        })
        .filter((r): r is NonNullable<typeof r> => r !== null);

      invoke("set_window_region", { rects }).catch(() => {});
    };

    const scheduleSync = () => {
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(sendRegion);
    };

    scheduleSync();

    const observer = new ResizeObserver(scheduleSync);
    root
      .querySelectorAll<HTMLElement>(".card-slot, .round-btn, .update-pill")
      .forEach((el) => {
        observer.observe(el);
      });
    window.addEventListener("resize", scheduleSync);

    return () => {
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
      }
      observer.disconnect();
      window.removeEventListener("resize", scheduleSync);
    };
  }, [cards, frontHeight, availableUpdate]);

  useEffect(() => {
    const applyCards = (next: CardView[]) => {
      const newlyArrived = next.filter((c) => !seenIdsRef.current.has(c.request_id));
      seenIdsRef.current = new Set(next.map((c) => c.request_id));
      if (soundRef.current && newlyArrived.length > 0) {
        const hasApproval = newlyArrived.some((c) => c.kind === "approval");
        playChime(hasApproval ? "approval" : "completion");
      }
      setCards(next);
    };

    invoke<CardView[]>("get_cards").then(applyCards).catch(() => {});
    const unlisten = listen<CardView[]>("cards-updated", (event) => {
      applyCards(event.payload);
    });

    invoke<UpdateInfo | null>("get_available_update")
      .then((info) => {
        if (info) setAvailableUpdate(info);
      })
      .catch(() => {});
    const unlistenUpdate = listen<UpdateInfo>("update-available", (event) => {
      setAvailableUpdate(event.payload);
    });

    return () => {
      unlisten.then((fn) => fn()).catch(() => {});
      unlistenUpdate.then((fn) => fn()).catch(() => {});
    };
  }, []);

  const handleUpdate = () => {
    if (!availableUpdate || updating) return;
    setUpdating(true);
    invoke("trigger_update").catch(() => setUpdating(false));
  };

  const toggleSound = () => {
    setSoundEnabled((prev) => {
      const next = !prev;
      localStorage.setItem("agy-pop:sound-enabled", String(next));
      return next;
    });
  };

  const cycleTheme = () => {
    setThemeIndex((prev) => {
      const next = (prev + 1) % BG_THEMES.length;
      localStorage.setItem("agy-pop:bg-color-index", String(next));
      return next;
    });
  };

  const handleResolve = (
    requestId: string,
    action: "approve" | "open_terminal" | "cancel",
  ) => {
    invoke("resolve_approval", { requestId, action }).catch(() => {});
  };

  const handleDismiss = (requestId: string) => {
    invoke("dismiss_completion", { requestId }).catch(() => {});
  };

  const handleOpenCompletionTerminal = (requestId: string) => {
    invoke("open_completion_terminal", { requestId }).catch(() => {});
  };

  const activeTheme = BG_THEMES[themeIndex];

  return (
    <div
      ref={overlayRef}
      className="overlay-root"
      style={{ "--card-bg": activeTheme.hex } as React.CSSProperties}
    >
      <main className="deck">
        {cards.map((card, index) => {
          const isFront = index === 0;
          const slotStyle: React.CSSProperties = {
            zIndex: BASE_Z_INDEX - index,
            height: !isFront && frontHeight > 0 ? `${frontHeight + index * STACK_PEEK_PX}px` : undefined,
          };

          return (
            <div
              key={card.request_id}
              ref={isFront ? frontCardRef : undefined}
              className={`card-slot ${isFront ? "card-slot--front" : "card-slot--behind"}`}
              style={slotStyle}
            >
              {card.kind === "approval" ? (
                <ApprovalCard card={card} onResolve={handleResolve} />
              ) : (
                <CompletionCard
                  card={card}
                  onDismiss={handleDismiss}
                  onOpenTerminal={handleOpenCompletionTerminal}
                />
              )}
            </div>
          );
        })}
      </main>

      {cards.length > 0 && (
        <div className="floating-controls">
          <button
            className={`round-btn ${soundEnabled ? "round-btn--active" : ""}`}
            onClick={toggleSound}
            title={soundEnabled ? "Mute notification sound" : "Unmute notification sound"}
            aria-label="Toggle notification sound"
          >
            <SpeakerIcon muted={!soundEnabled} />
          </button>
          <button
            className="round-btn round-btn--theme"
            onClick={cycleTheme}
            title={`Background: ${activeTheme.name} (${activeTheme.hex})`}
            aria-label="Toggle popup background color"
          >
            <span
              className="color-dot"
              style={{ backgroundColor: activeTheme.hex }}
            />
          </button>
          {availableUpdate && (
            <button
              className="update-pill"
              disabled={updating}
              onClick={handleUpdate}
              title={`Update agy-pop to v${availableUpdate.version}`}
            >
              {updating ? "Updating..." : `Update to v${availableUpdate.version}`}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

export default App;
