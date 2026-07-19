import { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import type { HistoryEntry, AppSettings } from "./types";
import logoUrl from "./assets/logo.png";

type View = "onboarding" | "history" | "settings";

const isMac = navigator.userAgent.includes("Mac");
const modKey = isMac ? "⌘" : "Ctrl";
const defaultHotkey = isMac ? "右 ⌘" : "右 Ctrl";

const OPENAI_MODELS = [
  { value: "gpt-4o-transcribe", label: "gpt-4o-transcribe" },
  { value: "gpt-4o-mini-transcribe", label: "gpt-4o-mini-transcribe" },
  { value: "whisper-1", label: "whisper-1" },
];
const GEMINI_MODELS = [
  { value: "gemini-3-flash-preview", label: "Gemini 3 Flash" },
  { value: "gemini-3.1-pro-preview", label: "Gemini 3.1 Pro" },
];
const SILICONFLOW_MODELS = [
  { value: "FunAudioLLM/SenseVoiceSmall", label: "SenseVoice Small (免费)" },
  { value: "TeleAI/TeleSpeechASR", label: "TeleSpeech ASR" },
];
const ALIYUN_MODELS = [
  { value: "fun-asr-realtime", label: "Fun-ASR Realtime（推荐）" },
  { value: "paraformer-realtime-v2", label: "Paraformer Realtime v2" },
];
const DEFAULT_MODELS: Record<string, string> = {
  openai: "gpt-4o-transcribe",
  gemini: "gemini-3-flash-preview",
  siliconflow: "FunAudioLLM/SenseVoiceSmall",
  aliyun: "fun-asr-realtime",
};
function builtInModels(provider: string) {
  if (provider === "gemini") return GEMINI_MODELS;
  if (provider === "siliconflow") return SILICONFLOW_MODELS;
  if (provider === "aliyun") return ALIYUN_MODELS;
  return OPENAI_MODELS;
}

function normalizeModelId(value: string) {
  let normalized = value
    .trim()
    .replace(/[\u200B-\u200D\uFEFF]/g, "")
    .replace(/[／⁄]/g, "/")
    .replace(/：/g, ":");

  const wrappers: Array<[string, string]> = [
    ["`", "`"], ["\"", "\""], ["'", "'"], ["“", "”"], ["‘", "’"],
  ];
  const wrapper = wrappers.find(([start, end]) => normalized.startsWith(start) && normalized.endsWith(end));
  if (wrapper && normalized.length >= 2) {
    normalized = normalized.slice(wrapper[0].length, -wrapper[1].length).trim();
  }
  return normalized;
}

function modelIdError(modelId: string) {
  if (!modelId) return "请输入模型 ID";
  if (modelId.length > 200) return "模型 ID 不能超过 200 个字符";
  if (/[\s\u0000-\u001F\u007F]/u.test(modelId)) return "模型 ID 不能包含空格或控制字符";
  return null;
}

const HISTORY_LIMIT_OPTIONS = [
  { value: 0, label: "无限制" },
  { value: 50, label: "50 条" },
  { value: 100, label: "100 条" },
  { value: 200, label: "200 条" },
  { value: 500, label: "500 条" },
];

function displayShortcut(s: string): string {
  if (!s) return defaultHotkey;
  return s
    .replace("CmdOrCtrl", modKey)
    .replace("Cmd", "⌘")
    .replace("Ctrl", "Ctrl")
    .replace("Shift", "⇧")
    .replace("Alt", isMac ? "⌥" : "Alt")
    .replace(/\+/g, " ");
}

function codeToTauriKey(code: string): string | null {
  if (code.startsWith("Key") && code.length === 4) return code.charAt(3);
  if (code.startsWith("Digit") && code.length === 6) return code.charAt(5);
  if (/^F\d{1,2}$/.test(code)) return code;
  const map: Record<string, string> = {
    Space: "Space", Tab: "Tab", Enter: "Enter", Escape: "Escape",
    Backspace: "Backspace", Delete: "Delete",
    ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
    Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown",
    Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]",
    Backslash: "\\", Semicolon: ";", Quote: "'",
    Comma: ",", Period: ".", Slash: "/", Backquote: "`",
  };
  return map[code] ?? null;
}

// Icons as components
const CopyIcon = () => (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
    <rect x="9" y="9" width="13" height="13" rx="2" />
    <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
  </svg>
);

const RetryIcon = ({ spinning = false }: { spinning?: boolean }) => (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" style={spinning ? { animation: "spin 1s linear infinite" } : undefined}>
    {spinning ? (
      <path d="M21 12a9 9 0 1 1-6.219-8.56" />
    ) : (
      <>
        <polyline points="23 4 23 10 17 10" />
        <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
      </>
    )}
  </svg>
);

const DeleteIcon = () => (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
    <polyline points="3 6 5 6 21 6" />
    <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
  </svg>
);

const MicIcon = () => (
  <svg width="48" height="48" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
    <path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z" />
    <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
    <line x1="12" y1="19" x2="12" y2="23" />
    <line x1="8" y1="23" x2="16" y2="23" />
  </svg>
);

const SettingsIcon = () => (
  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
    <circle cx="12" cy="12" r="3" />
    <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z" />
  </svg>
);

const CheckIcon = () => (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round">
    <polyline points="20 6 9 17 4 12" />
  </svg>
);

function ShortcutInput({ shortcut, onCapture }: { shortcut: string; onCapture: (s: string) => void }) {
  const [recording, setRecording] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pausedRef = useRef(false);

  useEffect(() => {
    return () => {
      if (pausedRef.current) {
        invoke("resume_shortcut");
        pausedRef.current = false;
      }
    };
  }, []);

  const handleClick = async () => {
    if (recording) return;
    if (!pausedRef.current) {
      pausedRef.current = true;
      await invoke("pause_shortcut");
    }
    setRecording(true);
    setError(null);
  };

  const handleBlur = async () => {
    setRecording(false);
    if (pausedRef.current) {
      pausedRef.current = false;
      await invoke("resume_shortcut");
    }
  };

  const handleKeyDown = async (e: React.KeyboardEvent) => {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    if (["Control", "Shift", "Alt", "Meta"].includes(e.key)) return;
    if (!e.metaKey && !e.ctrlKey && !e.altKey) {
      setError("快捷键必须包含修饰键");
      return;
    }
    const mainKey = codeToTauriKey(e.code);
    if (!mainKey) return;
    const parts: string[] = [];
    if (e.metaKey || e.ctrlKey) parts.push("CmdOrCtrl");
    if (e.shiftKey) parts.push("Shift");
    if (e.altKey) parts.push("Alt");
    parts.push(mainKey);
    setError(null);
    setRecording(false);
    onCapture(parts.join("+"));
    if (pausedRef.current) {
      pausedRef.current = false;
      await invoke("resume_shortcut");
    }
  };

  return (
    <div>
      <div
        tabIndex={0}
        className={`shortcut-input ${recording ? "recording" : ""}`}
        onClick={handleClick}
        onBlur={handleBlur}
        onKeyDown={handleKeyDown}
      >
        {recording ? "请按下快捷键..." : displayShortcut(shortcut)}
      </div>
      {error && <p className="text-xs mt-2" style={{ color: "var(--red)" }}>{error}</p>}
    </div>
  );
}

function App() {
  const [view, setView] = useState<View>("history");
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [expandedId, setExpandedId] = useState<number | null>(null);
  const [copied, setCopied] = useState<number | null>(null);
  const [retrying, setRetrying] = useState<number | null>(null);
  const [microphoneOk, setMicrophoneOk] = useState(false);
  const [accessibilityOk, setAccessibilityOk] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [apiKeyStatus, setApiKeyStatus] = useState<"untested" | "testing" | "ok" | "error">("untested");
  const [apiKeyError, setApiKeyError] = useState<string | null>(null);
  const [updateVersion, setUpdateVersion] = useState<string | null>(null);
  const [updateBlocked, setUpdateBlocked] = useState(false);
  const [addingCustomModel, setAddingCustomModel] = useState(false);
  const [customModelDraft, setCustomModelDraft] = useState("");
  const [customModelError, setCustomModelError] = useState<string | null>(null);
  const [customModelNotice, setCustomModelNotice] = useState<string | null>(null);

  const loadHistory = useCallback(async () => {
    const entries = await invoke<HistoryEntry[]>("get_history");
    setHistory(entries);
  }, []);

  const loadSettings = useCallback(async () => {
    const s = await invoke<AppSettings>("get_settings");
    setSettings(s);
    const key = s.provider === "gemini" ? s.gemini_api_key : s.provider === "siliconflow" ? s.siliconflow_api_key : s.provider === "aliyun" ? s.aliyun_api_key : s.api_key;
    if (!key || (s.provider === "aliyun" && !s.aliyun_workspace_id)) setView("onboarding");
  }, []);

  const checkPermissions = useCallback(async () => {
    const [mic, acc] = await Promise.all([
      invoke<boolean>("check_microphone"),
      invoke<boolean>("check_accessibility"),
    ]);
    setMicrophoneOk(mic);
    setAccessibilityOk(acc);
  }, []);

  const waitForPermission = useCallback(
    async (command: "check_microphone" | "check_accessibility", setter: (value: boolean) => void, attempts = 15) => {
      for (let attempt = 0; attempt < attempts; attempt += 1) {
        const ok = await invoke<boolean>(command);
        setter(ok);
        if (ok) return true;
        if (attempt < attempts - 1) {
          await new Promise((resolve) => setTimeout(resolve, 1000));
        }
      }
      return false;
    },
    [],
  );

  useEffect(() => {
    loadHistory();
    loadSettings();
    checkPermissions();
    const unlisten1 = listen("history-updated", () => loadHistory());
    const unlisten2 = listen<string>("transcription-error", (e) => {
      setErrorMsg(e.payload);
      setTimeout(() => setErrorMsg(null), 5000);
    });
    const unlisten3 = listen<{ version: string }>("update-downloaded", (e) => {
      setUpdateVersion(e.payload.version);
    });
    return () => {
      unlisten1.then((f) => f());
      unlisten2.then((f) => f());
      unlisten3.then((f) => f());
    };
  }, [loadHistory, loadSettings, checkPermissions]);

  useEffect(() => {
    if (microphoneOk && accessibilityOk) return;
    const permInterval = setInterval(checkPermissions, 2000);
    return () => clearInterval(permInterval);
  }, [microphoneOk, accessibilityOk, checkPermissions]);

  useEffect(() => {
    if (!accessibilityOk) return;
    invoke("initialize_enigo").catch((error) => {
      console.error("Failed to initialize auto-paste:", error);
    });
  }, [accessibilityOk]);

  const handleEnableMicrophone = useCallback(async () => {
    await invoke("request_microphone");
    await waitForPermission("check_microphone", setMicrophoneOk);
  }, [waitForPermission]);

  const handleEnableAccessibility = useCallback(async () => {
    await invoke("request_accessibility");
    await waitForPermission("check_accessibility", setAccessibilityOk);
  }, [waitForPermission]);

  const copyText = async (text: string, id: number) => {
    await writeText(text);
    setCopied(id);
    setTimeout(() => setCopied(null), 1500);
  };

  const deleteEntry = async (id: number) => {
    await invoke("delete_history_entry", { id });
    setHistory((h) => h.filter((e) => e.id !== id));
  };

  const retryEntry = async (id: number) => {
    setRetrying(id);
    try {
      await invoke("retry_transcription", { id });
      await loadHistory();
    } catch (e) {
      console.error("Retry failed:", e);
    }
    setRetrying(null);
  };

  const saveSettings = async () => {
    if (!settings) return;
    await invoke("save_settings", { settings });
  };

  const testApiKey = async (key: string, provider: string) => {
    if (!key) return;
    setApiKeyStatus("testing");
    setApiKeyError(null);
    try {
      await invoke("validate_api_key", { apiKey: key, provider, workspaceId: settings?.aliyun_workspace_id || null });
      setApiKeyStatus("ok");
    } catch (e) {
      setApiKeyStatus("error");
      setApiKeyError(String(e));
    }
  };

  const addCustomModel = () => {
    if (!settings) return;
    const modelId = normalizeModelId(customModelDraft);
    const validationError = modelIdError(modelId);
    if (validationError) {
      setCustomModelError(validationError);
      return;
    }

    const customModels = settings.custom_models || {};
    const providerModels = customModels[settings.provider] || [];
    const isBuiltIn = builtInModels(settings.provider).some((model) => model.value === modelId);
    setSettings({
      ...settings,
      model: modelId,
      custom_models: {
        ...customModels,
        [settings.provider]: isBuiltIn || providerModels.includes(modelId)
          ? providerModels
          : [...providerModels, modelId],
      },
    });
    setCustomModelDraft("");
    setCustomModelError(null);
    setCustomModelNotice(
      isBuiltIn
        ? `${modelId} 已在内置列表中，已为你选中`
        : `${modelId} 已添加并选中`,
    );
    setAddingCustomModel(false);
  };

  const removeCustomModel = (modelId: string) => {
    if (!settings) return;
    const customModels = settings.custom_models || {};
    const remaining = (customModels[settings.provider] || []).filter((id) => id !== modelId);
    setSettings({
      ...settings,
      model: settings.model === modelId ? DEFAULT_MODELS[settings.provider] : settings.model,
      custom_models: { ...customModels, [settings.provider]: remaining },
    });
  };

  const activeApiKey = settings ? (
    settings.provider === "gemini" ? settings.gemini_api_key :
    settings.provider === "siliconflow" ? settings.siliconflow_api_key :
    settings.provider === "aliyun" ? settings.aliyun_api_key :
    settings.api_key
  ) : "";

  const formatTime = (ts: number) => {
    const d = new Date(ts * 1000);
    const now = new Date();
    const diff = now.getTime() - d.getTime();
    
    if (diff < 60000) return "刚刚";
    if (diff < 3600000) return `${Math.floor(diff / 60000)} 分钟前`;
    if (d.toDateString() === now.toDateString()) {
      return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    }
    const yesterday = new Date(now);
    yesterday.setDate(yesterday.getDate() - 1);
    if (d.toDateString() === yesterday.toDateString()) {
      return "昨天";
    }
    return d.toLocaleDateString([], { month: "short", day: "numeric" });
  };

  const formatDuration = (ms: number | null) => {
    if (!ms) return "";
    const secs = Math.round(ms / 1000);
    if (secs < 60) return `${secs}s`;
    const mins = Math.floor(secs / 60);
    const remainSecs = secs % 60;
    return `${mins}m${remainSecs}s`;
  };

  // === Onboarding View ===
  if (view === "onboarding" && settings) {
    const canProceed = apiKeyStatus === "ok" && microphoneOk && (isMac ? accessibilityOk : true);
    return (
      <div className="p-6 max-w-md mx-auto">
        <div className="flex flex-col items-center mb-8">
          <img src={logoUrl} alt="" width={48} height={48} className="mb-3" />
          <h1 className="text-xl font-semibold">NanoWhisper</h1>
          <p className="text-sm mt-1" style={{ color: "var(--text-secondary)" }}>极简语音转文字</p>
        </div>

        <div className="space-y-6">
          {/* Step 1: Provider */}
          <div className="glass-card p-4">
            <div className="flex items-center gap-3 mb-3">
              <span className="flex items-center justify-center w-6 h-6 rounded-full text-xs font-medium" style={{ background: "var(--accent)", color: "white" }}>1</span>
              <span className="font-medium">语音服务</span>
              {apiKeyStatus === "ok" && <span className="ml-auto" style={{ color: "var(--green)" }}><CheckIcon /></span>}
            </div>
            <select
              value={settings.provider}
              onChange={(e) => {
                const p = e.target.value;
                setSettings({ ...settings, provider: p, model: DEFAULT_MODELS[p] || "gpt-4o-transcribe" });
                setApiKeyStatus("untested");
                setApiKeyError(null);
              }}
              className="w-full mb-3"
            >
              <option value="siliconflow">硅基流动 (推荐，有免费额度)</option>
              <option value="aliyun">阿里云百炼（实时识别）</option>
              <option value="openai">OpenAI</option>
              <option value="gemini">Gemini</option>
            </select>
            {settings.provider === "aliyun" ? (
              <div className="space-y-2">
                <input
                  type="password"
                  value={settings.aliyun_api_key}
                  onChange={(e) => { setSettings({ ...settings, aliyun_api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }}
                  placeholder="阿里云 DashScope API Key（sk-...）"
                  className="w-full"
                />
                <input
                  value={settings.aliyun_workspace_id}
                  onChange={(e) => { setSettings({ ...settings, aliyun_workspace_id: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }}
                  placeholder="Workspace ID（必填）"
                  className="w-full"
                />
              </div>
            ) : settings.provider === "gemini" ? (
              <input
                type="password"
                value={settings.gemini_api_key}
                onChange={(e) => { setSettings({ ...settings, gemini_api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }}
                placeholder="AIza..."
                className="w-full"
              />
            ) : settings.provider === "siliconflow" ? (
              <input
                type="password"
                value={settings.siliconflow_api_key}
                onChange={(e) => { setSettings({ ...settings, siliconflow_api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }}
                placeholder="sk-..."
                className="w-full"
              />
            ) : (
              <input
                type="password"
                value={settings.api_key}
                onChange={(e) => { setSettings({ ...settings, api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }}
                placeholder="sk-proj-..."
                className="w-full"
              />
            )}
            <button
              onClick={() => testApiKey(activeApiKey, settings.provider)}
              disabled={!activeApiKey || apiKeyStatus === "testing"}
              className={`btn-primary mt-3 ${apiKeyStatus === "ok" ? "success" : ""}`}
            >
              {apiKeyStatus === "testing" ? "测试中..." : apiKeyStatus === "ok" ? "✓ 已连接" : "测试连接"}
            </button>
            {apiKeyStatus === "error" && apiKeyError && (
              <p className="text-xs mt-2" style={{ color: "var(--red)" }}>{apiKeyError}</p>
            )}
          </div>

          {/* Step 2: Microphone */}
          <div className="glass-card p-4">
            <div className="flex items-center gap-3 mb-3">
              <span className="flex items-center justify-center w-6 h-6 rounded-full text-xs font-medium" style={{ background: "var(--accent)", color: "white" }}>2</span>
              <span className="font-medium">麦克风</span>
              {microphoneOk && <span className="ml-auto" style={{ color: "var(--green)" }}><CheckIcon /></span>}
            </div>
            {microphoneOk ? (
              <div className="status-badge ready">● 已启用</div>
            ) : (
              <button onClick={handleEnableMicrophone} className="btn-primary">允许麦克风</button>
            )}
          </div>

          {/* Step 3: Accessibility */}
          <div className="glass-card p-4">
            <div className="flex items-center gap-3 mb-3">
              <span className="flex items-center justify-center w-6 h-6 rounded-full text-xs font-medium" style={{ background: "var(--accent)", color: "white" }}>3</span>
              <span className="font-medium">辅助功能</span>
              {accessibilityOk && <span className="ml-auto" style={{ color: "var(--green)" }}><CheckIcon /></span>}
            </div>
            {accessibilityOk ? (
              <div className="status-badge ready">● 已启用</div>
            ) : (
              <>
                <button onClick={handleEnableAccessibility} className="btn-primary">允许辅助功能</button>
                <p className="text-xs mt-2" style={{ color: "var(--text-secondary)" }}>自动粘贴和快捷键所需</p>
              </>
            )}
          </div>

          {/* Step 4: Shortcut */}
          <div className="glass-card p-4">
            <div className="flex items-center gap-3 mb-3">
              <span className="flex items-center justify-center w-6 h-6 rounded-full text-xs font-medium" style={{ background: "var(--badge-bg)", color: "var(--text-secondary)" }}>4</span>
              <span className="font-medium">快捷键</span>
              <span className="text-xs" style={{ color: "var(--text-secondary)" }}>(可选)</span>
            </div>
            <p className="text-xs mb-3" style={{ color: "var(--text-secondary)" }}>
              默认: {defaultHotkey} · 按下开始录音，再按停止
            </p>
            <ShortcutInput shortcut={settings.shortcut} onCapture={(s) => setSettings({ ...settings, shortcut: s })} />
          </div>
        </div>

        <button
          onClick={() => { saveSettings(); setView("history"); }}
          disabled={!canProceed}
          className="btn-primary mt-6"
          style={{ opacity: canProceed ? 1 : 0.5 }}
        >
          开始使用
        </button>
      </div>
    );
  }

  // === Settings View ===
  if (view === "settings" && settings) {
    return (
      <div className="p-4 max-w-md mx-auto">
        <div className="flex items-center justify-between mb-6">
          <h1 className="text-lg font-semibold">设置</h1>
          <button onClick={() => { saveSettings(); setView("history"); }} className="text-sm font-medium" style={{ color: "var(--accent)" }}>完成</button>
        </div>

        <div className="space-y-6">
          {/* Provider & API Key */}
          <div>
            <div className="section-title">语音服务</div>
            <div className="glass-card p-4 space-y-3">
              <select value={settings.provider} onChange={(e) => {
                const p = e.target.value;
                setSettings({ ...settings, provider: p, model: DEFAULT_MODELS[p] || "gpt-4o-transcribe" });
                setAddingCustomModel(false);
                setCustomModelDraft("");
                setCustomModelError(null);
                setCustomModelNotice(null);
                setApiKeyStatus("untested");
                setApiKeyError(null);
              }} className="w-full">
                <option value="siliconflow">硅基流动</option>
                <option value="aliyun">阿里云百炼（实时识别）</option>
                <option value="openai">OpenAI</option>
                <option value="gemini">Gemini</option>
              </select>
              {settings.provider === "aliyun" ? (
                <div className="space-y-2">
                  <input type="password" value={settings.aliyun_api_key} onChange={(e) => { setSettings({ ...settings, aliyun_api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }} placeholder="阿里云 DashScope API Key" className="w-full" />
                  <input value={settings.aliyun_workspace_id} onChange={(e) => { setSettings({ ...settings, aliyun_workspace_id: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }} placeholder="Workspace ID（必填）" className="w-full" />
                </div>
              ) : settings.provider === "gemini" ? (
                <input type="password" value={settings.gemini_api_key} onChange={(e) => { setSettings({ ...settings, gemini_api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }} placeholder="Gemini API 密钥" className="w-full" />
              ) : settings.provider === "siliconflow" ? (
                <input type="password" value={settings.siliconflow_api_key} onChange={(e) => { setSettings({ ...settings, siliconflow_api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }} placeholder="硅基流动 API 密钥" className="w-full" />
              ) : (
                <input type="password" value={settings.api_key} onChange={(e) => { setSettings({ ...settings, api_key: e.target.value }); setApiKeyStatus("untested"); setApiKeyError(null); }} placeholder="OpenAI API 密钥" className="w-full" />
              )}
              <button onClick={() => testApiKey(activeApiKey, settings.provider)} disabled={!activeApiKey || apiKeyStatus === "testing"} className={`btn-secondary w-full ${apiKeyStatus === "ok" ? "success" : ""}`} style={apiKeyStatus === "ok" ? { background: "var(--green-bg)", color: "var(--green)" } : undefined}>
                {apiKeyStatus === "testing" ? "测试中..." : apiKeyStatus === "ok" ? "✓ 已连接" : "测试连接"}
              </button>
              {apiKeyStatus === "error" && apiKeyError && <p className="text-xs" style={{ color: "var(--red)" }}>{apiKeyError}</p>}
            </div>
          </div>

          {/* Model & Language */}
          <div>
            <div className="section-title">识别设置</div>
            <div className="glass-card p-4 space-y-3">
              <div>
                <div className="flex items-center justify-between mb-1">
                  <label className="block text-xs" style={{ color: "var(--text-secondary)" }}>模型</label>
                  <button
                    type="button"
                    className="text-xs font-medium"
                    style={{ color: "var(--accent)" }}
                    onClick={() => {
                      setAddingCustomModel((value) => !value);
                      setCustomModelError(null);
                      setCustomModelNotice(null);
                    }}
                  >
                    {addingCustomModel ? "取消" : "+ 添加模型"}
                  </button>
                </div>
                <select value={settings.model} onChange={(e) => setSettings({ ...settings, model: e.target.value })} className="w-full">
                  <optgroup label="内置模型">
                    {builtInModels(settings.provider).map((m) => (
                      <option key={m.value} value={m.value}>{m.label}</option>
                    ))}
                  </optgroup>
                  {(settings.custom_models?.[settings.provider] || []).length > 0 && (
                    <optgroup label="自定义模型">
                      {(settings.custom_models?.[settings.provider] || []).map((modelId) => (
                        <option key={modelId} value={modelId}>{modelId}</option>
                      ))}
                    </optgroup>
                  )}
                  {![
                    ...builtInModels(settings.provider).map((model) => model.value),
                    ...(settings.custom_models?.[settings.provider] || []),
                  ].includes(settings.model) && (
                    <option value={settings.model}>{settings.model}（当前）</option>
                  )}
                </select>
                {addingCustomModel && (
                  <div className="custom-model-editor">
                    <div className="custom-model-row">
                      <input
                        value={customModelDraft}
                        onChange={(e) => {
                          setCustomModelDraft(e.target.value);
                          setCustomModelError(null);
                          setCustomModelNotice(null);
                        }}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            addCustomModel();
                          }
                        }}
                        placeholder="例如：gpt-4o-transcribe"
                        className="min-w-0 flex-1"
                        autoFocus
                      />
                      <button type="button" onClick={addCustomModel} className="btn-secondary custom-model-add">添加</button>
                    </div>
                    <p className="text-xs mt-1" style={{ color: customModelError ? "var(--red)" : "var(--text-secondary)" }}>
                      {customModelError || "填写服务商提供的完整模型 ID"}
                    </p>
                  </div>
                )}
                {customModelNotice && (
                  <p className="text-xs mt-2" style={{ color: "var(--green)" }}>✓ {customModelNotice}</p>
                )}
                {(settings.custom_models?.[settings.provider] || []).length > 0 && (
                  <div className="custom-model-list">
                    {(settings.custom_models?.[settings.provider] || []).map((modelId) => (
                      <div key={modelId} className="custom-model-item">
                        <span title={modelId}>{modelId}</span>
                        <button type="button" onClick={() => removeCustomModel(modelId)} aria-label={`删除模型 ${modelId}`}>×</button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
              <div>
                <label className="block text-xs mb-1" style={{ color: "var(--text-secondary)" }}>语言</label>
                <select value={settings.language} onChange={(e) => setSettings({ ...settings, language: e.target.value })} className="w-full">
                  <option value="auto">自动检测</option>
                  <option value="zh">中文</option>
                  <option value="en">英语</option>
                  <option value="ja">日语</option>
                  <option value="ko">韩语</option>
                  <option value="es">西班牙语</option>
                  <option value="fr">法语</option>
                  <option value="de">德语</option>
                </select>
              </div>
              {settings.provider === "openai" && (
                <div>
                  <label className="block text-xs mb-1" style={{ color: "var(--text-secondary)" }}>常用词汇</label>
                  <textarea
                    value={settings.custom_vocabulary || ""}
                    onChange={(e) => setSettings({ ...settings, custom_vocabulary: e.target.value })}
                    placeholder="人名、专有名词等，帮助更准确识别"
                    rows={2}
                    className="w-full resize-none"
                  />
                </div>
              )}
            </div>
          </div>

          {/* Shortcuts & Sound */}
          <div>
            <div className="section-title">交互</div>
            <div className="glass-card p-4 space-y-4">
              <div>
                <label className="block text-xs mb-2" style={{ color: "var(--text-secondary)" }}>快捷键 (默认: {defaultHotkey})</label>
                <ShortcutInput shortcut={settings.shortcut} onCapture={(s) => setSettings({ ...settings, shortcut: s })} />
                {settings.shortcut && (
                  <button onClick={() => setSettings({ ...settings, shortcut: "" })} className="text-xs mt-2" style={{ color: "var(--accent)" }}>重置为默认</button>
                )}
              </div>
              <div className="flex items-center justify-between">
                <span className="text-sm">提示音</span>
                <div className={`toggle ${settings.sound_enabled ? "active" : ""}`} onClick={() => setSettings({ ...settings, sound_enabled: !settings.sound_enabled })} />
              </div>
            </div>
          </div>

          {/* History Settings */}
          <div>
            <div className="section-title">历史记录</div>
            <div className="glass-card p-4">
              <label className="block text-xs mb-2" style={{ color: "var(--text-secondary)" }}>最大保留条数</label>
              <select value={settings.history_limit} onChange={(e) => setSettings({ ...settings, history_limit: parseInt(e.target.value) })} className="w-full">
                {HISTORY_LIMIT_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>{opt.label}</option>
                ))}
              </select>
              <p className="text-xs mt-2" style={{ color: "var(--text-secondary)" }}>超出时自动删除最旧的记录</p>
            </div>
          </div>

          {/* Permissions */}
          <div>
            <div className="section-title">权限</div>
            <div className="glass-card p-4 space-y-3">
              <div className="flex items-center justify-between">
                <span className="text-sm">麦克风</span>
                {microphoneOk ? (
                  <span className="status-badge ready">● 已启用</span>
                ) : (
                  <button onClick={handleEnableMicrophone} className="btn-secondary">启用</button>
                )}
              </div>
              <div className="flex items-center justify-between">
                <span className="text-sm">辅助功能</span>
                {accessibilityOk ? (
                  <span className="status-badge ready">● 已启用</span>
                ) : (
                  <button onClick={handleEnableAccessibility} className="btn-secondary">启用</button>
                )}
              </div>
            </div>
          </div>

          <p className="text-center text-xs pt-2" style={{ color: "var(--text-secondary)", opacity: 0.5 }}>v{__APP_VERSION__}</p>
        </div>
      </div>
    );
  }

  // === History View ===
  // Determine ready status based on permissions and API key
  const isReady = microphoneOk && accessibilityOk && activeApiKey;
  
  return (
    <div className="flex flex-col h-screen max-w-md mx-auto">
      {/* Header */}
      <div className="flex items-center justify-between p-4 pb-2">
        <div className="flex items-center gap-2">
          <img src={logoUrl} alt="" width={24} height={24} />
          <h1 className="text-lg font-semibold">NanoWhisper</h1>
        </div>
        <button onClick={() => setView("settings")} className="icon-btn">
          <SettingsIcon />
        </button>
      </div>

      {/* Status & Shortcut */}
      <div className="px-4 py-2 flex items-center gap-3 flex-wrap">
        {isReady ? (
          <div className="status-badge ready">● 已就绪</div>
        ) : (
          <div className="status-badge error">● 未就绪</div>
        )}
        <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
          按 {displayShortcut(settings?.shortcut || "")} 开始录音
        </span>
        {!isReady && (
          <button 
            onClick={() => setView("settings")} 
            className="text-xs font-medium"
            style={{ color: "var(--accent)" }}
          >
            前往设置
          </button>
        )}
      </div>

      {/* GitHub Release update */}
      {updateVersion && (
        <div className="mx-4 mb-2 update-banner">
          <span>GitHub 版本 v{updateVersion} 已就绪</span>
          <button onClick={async () => {
            try {
              await invoke("restart_to_update");
            } catch (e) {
              if (String(e).includes("Recording")) {
                setUpdateBlocked(true);
                setTimeout(() => setUpdateBlocked(false), 3000);
              } else {
                setErrorMsg(String(e));
                setTimeout(() => setErrorMsg(null), 5000);
              }
            }
          }} className="font-medium">
            {updateBlocked ? "录音中..." : "重启更新"}
          </button>
        </div>
      )}

      {/* Error Banner */}
      {errorMsg && (
        <div className="mx-4 mb-2 error-banner">
          <span>⚠</span>
          <span>转录失败: {errorMsg}</span>
        </div>
      )}

      {/* History List */}
      <div className="flex-1 overflow-y-auto px-4 pb-4">
        {history.length === 0 ? (
          <div className="empty-state">
            <MicIcon />
            <p className="text-sm mb-1">暂无转录记录</p>
            <p className="text-xs" style={{ opacity: 0.7 }}>
              按 {displayShortcut(settings?.shortcut || "")} 开始录音
              <br />再按一次停止，按 Escape 取消
            </p>
          </div>
        ) : (
          <div className="space-y-2">
            {history.map((entry) => {
              const isFailed = entry.text.startsWith("[Error:");
              return (
                <div key={entry.id} className={`glass-card p-4 animate-fadeIn ${isFailed ? "" : ""}`} style={isFailed ? { borderColor: "rgba(255, 69, 58, 0.3)" } : undefined}>
                  {isFailed ? (
                    <div className="text-sm" style={{ color: "var(--red)" }}>
                      {entry.text.slice(1, -1)}
                    </div>
                  ) : (
                    <div
                      className="text-sm cursor-pointer leading-relaxed"
                      onClick={() => setExpandedId(expandedId === entry.id ? null : entry.id)}
                      style={{ userSelect: "text" }}
                    >
                      {expandedId === entry.id
                        ? entry.text
                        : entry.text.length > 100
                          ? entry.text.slice(0, 100) + "..."
                          : entry.text}
                    </div>
                  )}
                  
                  <div className="flex items-center justify-between mt-3">
                    <div className="flex items-center gap-2">
                      <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
                        {formatTime(entry.timestamp)}
                      </span>
                      {entry.duration_ms && (
                        <span className="meta-badge">{formatDuration(entry.duration_ms)}</span>
                      )}
                    </div>
                    <div className="flex gap-1">
                      {!isFailed && (
                        <button className={`icon-btn ${copied === entry.id ? "active" : ""}`} onClick={() => copyText(entry.text, entry.id)} title="复制">
                          <CopyIcon />
                        </button>
                      )}
                      {entry.audio_path && (
                        <button className="icon-btn" onClick={() => retryEntry(entry.id)} title="重试">
                          <RetryIcon spinning={retrying === entry.id} />
                        </button>
                      )}
                      <button className="icon-btn" onClick={() => deleteEntry(entry.id)} title="删除">
                        <DeleteIcon />
                      </button>
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

export default App;
