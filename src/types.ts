export interface HistoryEntry {
  id: number;
  text: string;
  model: string;
  timestamp: number;
  duration_ms: number | null;
  audio_path: string | null;
}

export interface AppSettings {
  provider: string;
  api_key: string;
  gemini_api_key: string;
  siliconflow_api_key: string;
  aliyun_api_key: string;
  aliyun_workspace_id: string;
  model: string;
  /** User-added model IDs, grouped by provider. */
  custom_models: Record<string, string[]>;
  language: string;
  shortcut: string;
  sound_enabled: boolean;
  overlay_x: number | null;
  overlay_y: number | null;
  /** Custom vocabulary for Whisper prompt (names, terms, etc.) - only used with OpenAI */
  custom_vocabulary: string;
  /** Maximum number of history entries to keep (0 = unlimited) */
  history_limit: number;
}
