import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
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
    };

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
      termination_reason?: string;
      created_at_ms: number;
    };

const APPROVE_COOLDOWN_MS = 600;

function projectLabel(cwd: string): string {
  const parts = cwd.replace(/\\/g, "/").split("/").filter(Boolean);
  return parts[parts.length - 1] || cwd || "session";
}

function shortSession(id: string): string {
  return id ? id.slice(0, 8) : "unknown";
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
        <span className="badge badge--approval">{card.tool_name}</span>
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
      </div>

      <footer className="card__actions">
        <button
          className="btn btn--approve"
          disabled={!armed}
          onClick={() => onResolve(card.request_id, "approve")}
          title={armed ? "Approve this request once" : "Wait a moment..."}
        >
          Approve
        </button>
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
          Cancel
        </button>
      </footer>
    </article>
  );
}

function CompletionCard({
  card,
  onDismiss,
}: {
  card: Extract<CardView, { kind: "completion" }>;
  onDismiss: (requestId: string) => void;
}) {
  return (
    <article className="card card--completion">
      <header className="card__header">
        <span className="badge badge--completion">Turn finished</span>
        <span className="meta" title={card.cwd}>
          {projectLabel(card.cwd)} · {shortSession(card.conversation_id)}
        </span>
      </header>
      <div className="card__body">
        <div className="card__summary">
          {card.last_user_input || "Antigravity finished its turn."}
        </div>
      </div>
      <footer className="card__actions">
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

  useEffect(() => {
    invoke<CardView[]>("get_cards").then(setCards).catch(() => {});
    const unlisten = listen<CardView[]>("cards-updated", (event) => {
      setCards(event.payload);
    });
    return () => {
      unlisten.then((fn) => fn()).catch(() => {});
    };
  }, []);

  const handleResolve = (
    requestId: string,
    action: "approve" | "open_terminal" | "cancel",
  ) => {
    invoke("resolve_approval", { requestId, action }).catch(() => {});
  };

  const handleDismiss = (requestId: string) => {
    invoke("dismiss_completion", { requestId }).catch(() => {});
  };

  return (
    <main className="deck">
      {cards.map((card) =>
        card.kind === "approval" ? (
          <ApprovalCard
            key={card.request_id}
            card={card}
            onResolve={handleResolve}
          />
        ) : (
          <CompletionCard
            key={card.request_id}
            card={card}
            onDismiss={handleDismiss}
          />
        ),
      )}
    </main>
  );
}

export default App;
