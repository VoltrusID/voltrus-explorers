import { invoke } from "@tauri-apps/api/core";
import { MessageSquare } from "lucide-react";
import { Button } from "./primitives";

/**
 * Opens a mail to support prefilled with the app's name and version, the build and the system, nothing else (mt-store
 * `feedback`). Where the app can't start the mail app itself (iOS), the link goes to the opener plugin or the webview.
 */
export async function reportProblem(): Promise<void> {
  try {
    await invoke("report_problem");
  } catch {
    const link = await invoke<string>("report_problem_link");
    try {
      await invoke("connect_open_url", { url: link });
    } catch {
      window.location.href = link;
    }
  }
}

/** "Report a problem or suggest something…" for an About dialog; also in the Help menu on macOS. */
export function ReportProblemButton({ block }: { block?: boolean }) {
  return (
    <Button
      size="sm"
      variant="ghost"
      block={block}
      icon={<MessageSquare size={14} strokeWidth={1.75} />}
      onClick={() => { reportProblem().catch(() => {}); }}
      title="Opens an email to support@voltrus.id with the app version, the build and your system. Nothing else is sent."
    >
      Report a problem or suggest something…
    </Button>
  );
}
