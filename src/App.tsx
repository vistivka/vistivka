import { useEffect, useLayoutEffect, useState } from "react";
import { api, isTauri } from "./lib/api";
import { useStore } from "./lib/store";
import { AccountsDialog } from "./components/AccountsDialog";
import { AiReplyDialog } from "./components/AiTools";
import { IssueList, IssueText } from "./components/Digest";
import { JournalList } from "./components/Journal";
import { useWidth, Splitter } from "./components/common";
import { ComposeWindow } from "./components/Compose";
import { UnlockDialog } from "./components/DataSettings";
import { InfoPanel } from "./components/InfoPanel";
import { ImportExportDialog } from "./components/ImportExportDialog";
import { MessageInfoDialog } from "./components/MessageInfoDialog";
import { McpAskDialog } from "./components/McpAskDialog";
import { MessageList } from "./components/MessageList";
import { ContactsPane } from "./components/Contacts";
import { CalendarPane } from "./components/Calendar";
import { printMessage } from "./lib/print";
import { Reader } from "./components/Reader";
import { AboutDialog, SettingsDialog } from "./components/SettingsDialog";
import { Sidebar } from "./components/Sidebar";
import { TitleBar } from "./components/TitleBar";

/** The page is drawn: show the window (unless the system started the app into the tray). */
function showWindow() {
  if (isTauri) void api.mainReady();
}

function useShortcuts() {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const s = useStore.getState();
      const el = e.target as HTMLElement;
      const typing =
        el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable;
      const ctrl = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();

      // An AI program's request is on screen: Esc declines it, other keys do nothing behind it.
      if (s.mcpAsks.length) {
        if (e.key === "Escape") void s.answerMcp(s.mcpAsks[0].id, false, false);
        if (!typing) e.preventDefault();
        return;
      }
      // The page itself never goes to the printer: Ctrl+P prints the open message.
      if (ctrl && key === "p") {
        e.preventDefault();
        if (!s.dialog && s.current && s.selected.length <= 1) void printMessage(s.current.id);
        return;
      }
      if (s.dialog) {
        if (e.key === "Escape") s.openDialog(null);
        return;
      }
      if (ctrl && key === "f") {
        e.preventDefault();
        document.getElementById("search")?.focus();
        return;
      }
      if (e.key === "F5") {
        e.preventDefault();
        s.refresh();
        return;
      }
      if (typing) return;

      const run = (fn: () => void) => {
        e.preventDefault();
        fn();
      };
      if (ctrl && key === "n") return run(() => void s.compose("new"));
      // The address book is on screen: the mail keys would act on mail out of sight.
      if (s.module !== "mail") return;
      if (ctrl && e.shiftKey && key === "r") return run(() => void s.compose("replyAll"));
      if (ctrl && key === "r") return run(() => void s.compose("reply"));
      if (ctrl && key === "l") return run(() => void s.compose("forward"));
      if (ctrl && key === "q") return run(() => void s.setSeen(true));
      if (ctrl && key === "u") return run(() => void s.setSeen(false));
      if (ctrl && key === "a")
        return run(() => useStore.setState({ selected: s.messages.map((m) => m.id), current: null }));
      if (e.key === "Delete") return run(() => void s.trash());
      if (e.key === "Insert") return run(() => void s.toggleFlag());
      if (e.key === "ArrowDown" || key === "j") return run(() => s.moveSelection(1));
      if (e.key === "ArrowUp" || key === "k") return run(() => s.moveSelection(-1));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

function MainWindow() {
  const ready = useStore((s) => s.ready);
  const theme = useStore((s) => s.theme);
  const dialog = useStore((s) => s.dialog);
  const toast = useStore((s) => s.toast);
  const showInfo = useStore((s) => s.settings.showInfoPanel);
  const module = useStore((s) => s.module);
  const journal = useStore((s) => s.journal);
  // In Summaries an issue is read where a letter is, until one of its letters is opened.
  const issue = useStore(
    (s) => s.module === "digest" && !s.journal && !s.current && !s.currentLoading && !s.currentError,
  );
  const [sideW, dragSide] = useWidth("vistivka.w.side", 270, 190, 420);
  const [listW, dragList] = useWidth("vistivka.w.list", 410, 300, 700);
  const [infoW, dragInfo] = useWidth("vistivka.w.info", 330, 240, 520);
  // The left column's room below the section buttons: the calendar and the address book draw their own lists there.
  const [side, setSide] = useState<HTMLDivElement | null>(null);

  useLayoutEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  useEffect(() => {
    useStore
      .getState()
      .init()
      .catch((e) => console.error("init failed", e))
      .finally(() => requestAnimationFrame(showWindow));
  }, []);

  useShortcuts();

  if (!ready) return null;
  return (
    <div className="app">
      <TitleBar />
      <div className="main">
        <Sidebar width={sideW} slot={setSide} />
        <Splitter onDrag={dragSide} />
        {module === "contacts" ? (
          <ContactsPane side={side} />
        ) : module === "calendar" ? (
          <CalendarPane side={side} />
        ) : (
          <>
            {/* Summaries: issues (or the AI journal) where the list is, the issue where a letter is read. */}
            {module !== "digest" ? (
              <MessageList width={listW} />
            ) : journal ? (
              <JournalList width={listW} />
            ) : (
              <IssueList width={listW} />
            )}
            <Splitter onDrag={dragList} />
            {issue ? <IssueText /> : <Reader />}
            {showInfo && (
              <>
                <Splitter onDrag={(dx) => dragInfo(-dx)} />
                <InfoPanel width={infoW} />
              </>
            )}
          </>
        )}
      </div>
      {dialog === "accounts" && <AccountsDialog />}
      {dialog === "settings" && <SettingsDialog />}
      {dialog === "transfer" && <ImportExportDialog />}
      {dialog === "about" && <AboutDialog />}
      {dialog === "unlock" && <UnlockDialog />}
      {dialog === "message" && <MessageInfoDialog />}
      {dialog === "aiReply" && <AiReplyDialog />}
      <McpAskDialog />
      {toast && (
        <div className={`toast ${toast.kind}`}>
          {toast.text}
          {toast.action && (
            <span
              className="link toast-action"
              onClick={() => {
                toast.action!.run();
                useStore.setState({ toast: null });
              }}
            >
              {toast.action.label}
            </span>
          )}
        </div>
      )}
    </div>
  );
}

export default function App() {
  return window.location.hash.startsWith("#compose") ? <ComposeWindow /> : <MainWindow />;
}
