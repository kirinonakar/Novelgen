export type ApiProvider = 'LM Studio' | 'Unsloth Desktop' | 'Google' | 'Ollama' | 'Ollama Cloud' | 'OpenCode Go' | 'Zen' | 'Cerebras' | 'OpenRouter';
export type ThinkingLevel = 'default' | 'none' | 'minimal' | 'low' | 'medium' | 'high' | 'xhigh' | 'max';
export type Language = 'Korean' | 'Japanese' | 'English';
export type ThemeMode = 'light' | 'dark';
export type TextDropTarget = 'systemPrompt' | 'seed' | 'plot' | 'novel';

export type GenerationStatus =
    | 'idle'
    | 'generating'
    | 'refining'
    | 'saving'
    | 'loading'
    | 'stopping'
    | 'completed'
    | 'cancelled'
    | 'error';

export interface ApiSettingsSnapshot {
    provider: ApiProvider;
    apiBase: string;
    modelName: string;
    thinkingLevel: ThinkingLevel;
}

export interface BatchSettingsSnapshot {
    batchCount: string;
    autoRefinePlot: boolean;
    autoRefinePlotInstructions: boolean;
    autoRefineNovel: boolean;
    autoRefineNovelInstructions: boolean;
}

export interface SavedAppSettings {
    provider: ApiProvider | null;
    apiBase: string | null;
    model: string | null;
    lmStudioBase: string | null;
    lmStudioModel: string | null;
    unslothDesktopBase: string | null;
    unslothDesktopModel: string | null;
    googleModel: string | null;
    ollamaBase: string | null;
    ollamaModel: string | null;
    ollamaCloudBase: string | null;
    ollamaCloudModel: string | null;
    opencodeGoBase: string | null;
    opencodeGoModel: string | null;
    zenBase: string | null;
    zenModel: string | null;
    cerebrasBase: string | null;
    cerebrasModel: string | null;
    openRouterBase: string | null;
    openRouterModel: string | null;
    thinkingLevel: ThinkingLevel;
    batch: BatchSettingsSnapshot;
}

export interface SystemPresetCatalog {
    presets: Map<string, string>;
    defaultPreset: string;
}

export interface PlotPromptInput {
    seed: string;
    language: Language;
    totalChapters: number;
}

export interface ApiSettingsViewState {
    provider: ApiProvider;
    apiBase: string;
    apiKey: string;
    showApiKey: boolean;
    modelName: string;
    modelOptions: string[];
    thinkingLevel: ThinkingLevel;
    apiStatus: string;
    isRefreshingModels: boolean;
}

export interface GenerationParamsViewState {
    language: Language;
    totalChapters: string;
    targetTokens: string;
    temperature: string;
    topP: string;
    repetitionPenalty: string;
}

export type TypographyScope = 'seed' | 'plot' | 'novel';
export type EditorSurface = 'seed' | 'plot' | 'novel';
export type EditorTab = 'edit' | 'preview';

export interface TypographyScopeViewState {
    fontSize: string;
    wrapWidth: string;
    comfort: boolean;
}

export type TypographyViewState = Record<TypographyScope, TypographyScopeViewState>;

export interface UiPreferencesViewState {
    theme: ThemeMode;
    editorFontFamily: string;
    installedFontFamilies: string[];
}

export interface RuntimeActivityViewState {
    isAutoSeedRunning: boolean;
    isAutoPlotInstructionsRunning: boolean;
    isPlotRunning: boolean;
    isNovelRunning: boolean;
    isAutoNovelInstructionsRunning: boolean;
    batchQueueCount: number;
    batchModeStatus: string;
    batchStartLabel: string;
    batchStopLabel: string;
    isBatchResume: boolean;
}

export interface PromptEditorViewState {
    isLoadingPresets: boolean;
    presetOptions: string[];
    selectedPreset: string;
    systemPrompt: string;
}

export interface SavedContentViewState {
    plotFiles: string[];
    selectedPlot: string;
    novelFiles: string[];
    selectedNovel: string;
}

export interface RefineInstructionsViewState {
    plot: string;
    novel: string;
}

export interface RuntimeStatusViewState {
    state: GenerationStatus;
    message: string;
}

export interface NovelChapterJumpOption {
    value: string;
    label: string;
    chapterNumber: number;
    offset: number;
}

export interface ConfirmDialogViewState {
    isOpen: boolean;
    title: string;
    message: string;
}

export interface EditorViewState {
    seed: string;
    plot: string;
    novel: string;
    tabs: Record<EditorSurface, EditorTab>;
    plotStatus: RuntimeStatusViewState;
    novelStatus: RuntimeStatusViewState;
    nextChapter: string;
    novelChapterJump: string;
    novelChapterJumpOptions: NovelChapterJumpOption[];
    plotRefineStartPart: string;
    plotRefineEndPart: string;
    novelRefineStartChapter: string;
    novelRefineEndChapter: string;
}

export interface RuntimeViewState {
    apiSettings: ApiSettingsViewState;
    activity: RuntimeActivityViewState;
    batchSettings: BatchSettingsSnapshot;
    confirmDialog: ConfirmDialogViewState;
    editor: EditorViewState;
    generationParams: GenerationParamsViewState;
    promptEditor: PromptEditorViewState;
    refineInstructions: RefineInstructionsViewState;
    savedContent: SavedContentViewState;
    uiPreferences: UiPreferencesViewState;
    typography: TypographyViewState;
}

export interface NovelgenRuntimeActions {
    onProviderChange: (provider: ApiProvider) => void;
    onLanguageChange: (language: Language) => void;
    onTotalChaptersChange: (totalChapters: string) => void;
    onTargetTokensChange: (targetTokens: string) => void;
    onThemeToggle: () => void;
    onRefreshModels: () => void;
    onApiBaseChange: (apiBase: string) => void;
    onApiKeyChange: (apiKey: string) => void;
    onModelChange: (modelName: string) => void;
    onThinkingLevelChange: (thinkingLevel: ThinkingLevel) => void;
    onSystemPresetChange: (presetName: string) => void;
    onSystemPromptChange: (systemPrompt: string) => void;
    onSavePrompt: (presetName: string) => Promise<void>;
    onDeletePrompt: (presetName: string) => Promise<void>;
    onResetPrompts: () => Promise<void>;
    onTemperatureChange: (temperature: string) => void;
    onTopPChange: (topP: string) => void;
    onRepetitionPenaltyChange: (repetitionPenalty: string) => void;
    onEditorFontFamilyChange: (fontFamily: string) => void;
    onFontSizeChange: (scope: TypographyScope, fontSize: string) => void;
    onWrapWidthChange: (scope: TypographyScope, wrapWidth: string) => void;
    onComfortModeChange: (scope: TypographyScope, comfort: boolean) => void;
    onPlotRefineInstructionsChange: (instructions: string) => void;
    onNovelRefineInstructionsChange: (instructions: string) => void;
    onBatchCountChange: (batchCount: string) => void;
    onBatchAutoRefinePlotChange: (enabled: boolean) => void;
    onBatchAutoRefinePlotInstructionsChange: (enabled: boolean) => void;
    onBatchAutoRefineNovelChange: (enabled: boolean) => void;
    onBatchAutoRefineNovelInstructionsChange: (enabled: boolean) => void;
    onOpenOutputFolder: () => void;
    onSeedChange: (seed: string) => void;
    onPlotContentChange: (content: string) => void;
    onNovelContentChange: (content: string) => void;
    onNextChapterChange: (chapter: string) => void;
    onPlotRefineStartPartChange: (part: string) => void;
    onPlotRefineEndPartChange: (part: string) => void;
    onNovelRefineStartChapterChange: (chapter: string) => void;
    onNovelRefineEndChapterChange: (chapter: string) => void;
    onNovelChapterJumpChange: (chapter: string) => void;
    onNovelScroll: () => void;
    onEditorTabChange: (surface: EditorSurface, tab: EditorTab) => void;
    onDroppedTextLoaded: (target: TextDropTarget, text: string) => void | Promise<void>;
    onConfirmDialogConfirm: () => void;
    onConfirmDialogCancel: () => void;
    onAutoSeed: () => void;
    onGeneratePlot: () => void;
    onStopPlot: () => void;
    onRefinePlot: () => void;
    onAutoPlotInstructions: () => void;
    onSavedPlotChange: (filename: string) => void;
    onRefreshPlots: () => void;
    onSavePlot: () => void;
    onLoadPlot: () => void;
    onSavedNovelChange: (filename: string) => void;
    onRefreshNovels: () => void;
    onLoadNovel: () => void;
    onSaveNovel: () => void;
    onFindNextChapter: () => void;
    onGenerateNovel: () => void;
    onRefineNovel: () => void;
    onStopNovel: () => void;
    onClearNovel: () => void;
    onAutoNovelInstructions: () => void;
    onBatchStart: () => void;
    onBatchStop: () => void;
}
