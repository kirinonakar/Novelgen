import { useState, type CSSProperties, type Ref } from 'react';
import { useTextFileDropTarget } from '../hooks/useTextFileDropTarget.js';
import type {
    ApiProvider,
    ApiSettingsViewState,
    BatchSettingsSnapshot,
    GenerationParamsViewState,
    PromptEditorViewState,
    RuntimeActivityViewState,
    ThinkingLevel,
} from '../types/app.js';
import type { ActionProps, AppProps } from './componentTypes.js';
import { AboutTitle } from './AboutTitle.js';
import { SystemPromptPresetDialog, type PresetOperation } from './SystemPromptPresetDialog.js';

const growStyle: CSSProperties = { flexGrow: 1 };
const hiddenGroupStyle: CSSProperties = { display: 'none' };
const readonlyQueueStyle: CSSProperties = { background: 'var(--bg-card)', cursor: 'not-allowed' };
const toplessToggleStyle: CSSProperties = { marginTop: 0 };

function ApiSettingsCard({
    actions,
    apiSettings,
}: ActionProps & { apiSettings: ApiSettingsViewState }) {
    return (
        <div className="card settings-group">
            <h2>🛠️ API SETTINGS</h2>

            <div className="input-group">
                <label htmlFor="api-provider">Provider</label>
                <select
                    id="api-provider"
                    className="inputbox"
                    value={apiSettings.provider}
                    onChange={event => actions.onProviderChange(event.currentTarget.value as ApiProvider)}
                >
                    <option value="LM Studio">LM Studio</option>
                    <option value="Unsloth Desktop">Unsloth Desktop</option>
                    <option value="Google">Google</option>
                    <option value="Ollama">Ollama</option>
                    <option value="Ollama Cloud">Ollama Cloud</option>
                    <option value="OpenCode Go">OpenCode Go</option>
                    <option value="Zen">OpenCode Zen</option>
                    <option value="Cerebras">Cerebras</option>
                    <option value="OpenRouter">OpenRouter</option>
                </select>
            </div>

            <div className="input-group">
                <label htmlFor="api-base">Endpoint URL</label>
                <input
                    id="api-base"
                    className="inputbox"
                    value={apiSettings.apiBase}
                    onChange={event => actions.onApiBaseChange(event.currentTarget.value)}
                />
            </div>

            <div className="input-group" id="group-api-key" style={apiSettings.showApiKey ? undefined : hiddenGroupStyle}>
                <label htmlFor="api-key">
                    {apiSettings.provider === 'Google'
                        ? 'Google API Key'
                        : apiSettings.provider === 'Ollama Cloud'
                            ? 'Ollama Cloud API Key'
                            : apiSettings.provider === 'Zen'
                                ? 'OpenCode Zen API Key (optional)'
                                : `${apiSettings.provider} API Key`}
                </label>
                <input
                    id="api-key"
                    type="password"
                    className="inputbox"
                    placeholder="Enter API Key"
                    value={apiSettings.apiKey}
                    onChange={event => actions.onApiKeyChange(event.currentTarget.value)}
                />
            </div>

            <div className="input-group">
                <div className="label-header">
                    <label htmlFor="model-name">Model Name</label>
                    <span id="api-status" className="status-msg">{apiSettings.apiStatus}</span>
                </div>
                <div className="auto-flex">
                    <select
                        id="model-name"
                        className="inputbox"
                        style={growStyle}
                        value={apiSettings.modelName}
                        onChange={event => actions.onModelChange(event.currentTarget.value)}
                    >
                        {apiSettings.modelOptions.map(model => (
                            <option key={model} value={model}>{model}</option>
                        ))}
                    </select>
                    <button
                        id="refresh-models-btn"
                        className="btn btn-icon"
                        type="button"
                        title="Refresh Models"
                        disabled={apiSettings.isRefreshingModels}
                        onClick={actions.onRefreshModels}
                    >
                        🔄
                    </button>
                </div>
            </div>

            <div className="input-group">
                <label htmlFor="thinking-level">Thinking Level</label>
                <select
                    id="thinking-level"
                    className="inputbox"
                    value={apiSettings.thinkingLevel}
                    title="default omits thinking parameters; none disables thinking when supported; unsupported levels may be mapped to the closest provider/model value"
                    onChange={event => actions.onThinkingLevelChange(event.currentTarget.value as ThinkingLevel)}
                >
                    <option value="default">default</option>
                    <option value="none">none</option>
                    <option value="minimal">minimal</option>
                    <option value="low">low</option>
                    <option value="medium">medium</option>
                    <option value="high">high</option>
                    <option value="xhigh">xhigh</option>
                    <option value="max">max</option>
                </select>
            </div>
        </div>
    );
}

function PersonaPromptCard({
    actions,
    promptEditor,
}: ActionProps & { promptEditor: PromptEditorViewState }) {
    const promptDrop = useTextFileDropTarget(
        'systemPrompt',
        'System Prompt Details',
        actions.onDroppedTextLoaded,
    );
    const [isExpanded, setIsExpanded] = useState(false);
    const [presetOperation, setPresetOperation] = useState<PresetOperation | null>(null);
    const { isLoadingPresets, presetOptions, selectedPreset } = promptEditor;
    const hasSelection = presetOptions.includes(selectedPreset);

    return (
        <div className="card settings-group">
            <h2>🎭 PERSONA &amp; PROMPT</h2>
            <div className="input-group">
                <label htmlFor="system-preset">System Preset</label>
                <div className="auto-flex">
                    <select
                        id="system-preset"
                        className="inputbox"
                        value={selectedPreset}
                        disabled={isLoadingPresets || !presetOptions.length}
                        onChange={event => actions.onSystemPresetChange(event.currentTarget.value)}
                    >
                        {!hasSelection ? (
                            <option value="" disabled>{isLoadingPresets ? 'Loading…' : 'Select a preset'}</option>
                        ) : null}
                        {presetOptions.map(preset => (
                            <option key={preset} value={preset}>{preset}</option>
                        ))}
                    </select>
                    <button
                        id="reset-prompt-presets-btn"
                        className="btn btn-secondary prompt-preset-button"
                        type="button"
                        title="Reset system presets"
                        aria-label="Reset system presets"
                        aria-haspopup="dialog"
                        disabled={isLoadingPresets}
                        onClick={() => setPresetOperation('reset')}
                    >
                        Reset
                    </button>
                </div>
            </div>
            <div
                className={`input-group${promptDrop.isDropActive ? ' file-drop-active' : ''}`}
                {...promptDrop.dropTargetProps}
            >
                <div className="label-header">
                    <div className="auto-flex" style={{ gap: '4px' }}>
                        <label htmlFor="system-prompt" style={{ marginBottom: 0 }}>System Prompt Details</label>
                        <button
                            className="btn btn-secondary btn-icon"
                            type="button"
                            style={{ width: '20px', height: '20px', padding: 0, fontSize: '0.6rem' }}
                            onClick={() => setIsExpanded(!isExpanded)}
                            title={isExpanded ? 'Collapse' : 'Expand'}
                        >
                            {isExpanded ? '▲' : '▼'}
                        </button>
                    </div>
                    <div className="auto-flex">
                        <button
                            id="save-prompt-btn"
                            className="btn btn-secondary btn-icon prompt-preset-button"
                            type="button"
                            title="Save system prompt"
                            aria-label="Save system prompt"
                            aria-haspopup="dialog"
                            disabled={isLoadingPresets}
                            onClick={() => setPresetOperation('save')}
                        >
                            <span aria-hidden="true">💾</span>
                        </button>
                        <button
                            id="delete-prompt-btn"
                            className="btn btn-secondary btn-icon prompt-preset-button"
                            type="button"
                            title="Delete selected system preset"
                            aria-label="Delete selected system preset"
                            aria-haspopup="dialog"
                            disabled={!hasSelection}
                            onClick={() => setPresetOperation('delete')}
                        >
                            <span aria-hidden="true">🗑️</span>
                        </button>
                    </div>
                </div>
                <textarea
                    id="system-prompt"
                    className="inputbox textarea-small"
                    rows={isExpanded ? 15 : 4}
                    spellCheck={false}
                    autoCorrect="off"
                    autoCapitalize="off"
                    disabled={isLoadingPresets}
                    value={promptEditor.systemPrompt}
                    onChange={event => actions.onSystemPromptChange(event.currentTarget.value)}
                />
            </div>
            {presetOperation ? (
                <SystemPromptPresetDialog
                    actions={actions}
                    operation={presetOperation}
                    promptEditor={promptEditor}
                    onClose={() => setPresetOperation(null)}
                />
            ) : null}
        </div>
    );
}

function GenerationParamsCard({
    actions,
    generationParams,
}: ActionProps & { generationParams: GenerationParamsViewState }) {
    return (
        <div className="card settings-group">
            <h2>⚙️ GENERATION PARAMS</h2>

            <div className="input-group provider-toggle">
                <label>Language</label>
                <div className="segmented-control">
                    <input type="radio" id="lang-ko" name="language" value="Korean" checked={generationParams.language === 'Korean'} onChange={() => actions.onLanguageChange('Korean')} />
                    <label htmlFor="lang-ko">Korean</label>
                    <input type="radio" id="lang-jp" name="language" value="Japanese" checked={generationParams.language === 'Japanese'} onChange={() => actions.onLanguageChange('Japanese')} />
                    <label htmlFor="lang-jp">Japanese</label>
                    <input type="radio" id="lang-en" name="language" value="English" checked={generationParams.language === 'English'} onChange={() => actions.onLanguageChange('English')} />
                    <label htmlFor="lang-en">English</label>
                </div>
            </div>

            <div className="auto-flex">
                <div className="input-group">
                    <label htmlFor="num-chapters">Total Chapters</label>
                    <input type="number" id="num-chapters" className="inputbox" value={generationParams.totalChapters} min="1" max="100" onChange={event => actions.onTotalChaptersChange(event.currentTarget.value)} />
                </div>
                <div className="input-group">
                    <label htmlFor="target-tokens">Target Tokens</label>
                    <input type="number" id="target-tokens" className="inputbox" value={generationParams.targetTokens} min="500" step="500" onChange={event => actions.onTargetTokensChange(event.currentTarget.value)} />
                </div>
            </div>

            <details className="advanced-params">
                <summary>📐 Advanced Sampling Params</summary>
                <div className="collapsible-content">
                    <div className="input-group">
                        <label htmlFor="temperature">Temperature (<span id="temp-val">{parseFloat(generationParams.temperature).toFixed(1)}</span>)</label>
                        <input type="range" id="temperature" min="0" max="2" step="0.1" value={generationParams.temperature} className="slider" onChange={event => actions.onTemperatureChange(event.currentTarget.value)} />
                    </div>
                    <div className="input-group">
                        <label htmlFor="top-p">Top-P (<span id="topp-val">{parseFloat(generationParams.topP).toFixed(2)}</span>)</label>
                        <input type="range" id="top-p" min="0" max="1" step="0.05" value={generationParams.topP} className="slider" onChange={event => actions.onTopPChange(event.currentTarget.value)} />
                    </div>
                    <div className="input-group">
                        <label htmlFor="repetition-penalty">Repetition Penalty (<span id="rp-val">{parseFloat(generationParams.repetitionPenalty).toFixed(2)}</span>)</label>
                        <input type="range" id="repetition-penalty" min="1" max="2" step="0.05" value={generationParams.repetitionPenalty} className="slider" onChange={event => actions.onRepetitionPenaltyChange(event.currentTarget.value)} />
                    </div>
                </div>
            </details>
        </div>
    );
}

function BatchModeCard({
    actions,
    activity,
    batchSettings,
}: ActionProps & {
    activity: RuntimeActivityViewState;
    batchSettings: BatchSettingsSnapshot;
}) {
    return (
        <div className="card settings-group">
            <h2>
                📦 BATCH MODE
                {activity.batchModeStatus ? <span className="batch-mode-status">: {activity.batchModeStatus}</span> : null}
            </h2>
            <div className="auto-flex">
                <div className="input-group">
                    <label htmlFor="batch-count">Batch Count</label>
                    <input
                        type="number"
                        id="batch-count"
                        className="inputbox"
                        value={batchSettings.batchCount}
                        min="1"
                        onChange={event => actions.onBatchCountChange(event.currentTarget.value)}
                    />
                </div>
                <div className="input-group">
                    <label>Queue Size</label>
                    <input type="text" id="queue-count" className="inputbox" value={activity.batchQueueCount} readOnly style={readonlyQueueStyle} />
                </div>
            </div>
            <div className="auto-flex batch-option-group">
                <label className="comfort-toggle" htmlFor="batch-auto-refine-plot" style={toplessToggleStyle}>
                    <input
                        type="checkbox"
                        id="batch-auto-refine-plot"
                        checked={batchSettings.autoRefinePlot}
                        onChange={event => actions.onBatchAutoRefinePlotChange(event.currentTarget.checked)}
                    />
                    <span>Auto refine plot</span>
                </label>
                <label className={`comfort-toggle${batchSettings.autoRefinePlot ? '' : ' dimmed'}`} htmlFor="batch-auto-refine-plot-instructions" style={toplessToggleStyle}>
                    <input
                        type="checkbox"
                        id="batch-auto-refine-plot-instructions"
                        checked={batchSettings.autoRefinePlotInstructions}
                        disabled={!batchSettings.autoRefinePlot}
                        onChange={event => actions.onBatchAutoRefinePlotInstructionsChange(event.currentTarget.checked)}
                    />
                    <span>Auto instructions</span>
                </label>
            </div>
            <div className="auto-flex batch-option-group">
                <label className="comfort-toggle" htmlFor="batch-auto-refine-novel" style={toplessToggleStyle}>
                    <input
                        type="checkbox"
                        id="batch-auto-refine-novel"
                        checked={batchSettings.autoRefineNovel}
                        onChange={event => actions.onBatchAutoRefineNovelChange(event.currentTarget.checked)}
                    />
                    <span>Auto refine novel</span>
                </label>
                <label className={`comfort-toggle${batchSettings.autoRefineNovel ? '' : ' dimmed'}`} htmlFor="batch-auto-refine-novel-instructions" style={toplessToggleStyle}>
                    <input
                        type="checkbox"
                        id="batch-auto-refine-novel-instructions"
                        checked={batchSettings.autoRefineNovelInstructions}
                        disabled={!batchSettings.autoRefineNovel}
                        onChange={event => actions.onBatchAutoRefineNovelInstructionsChange(event.currentTarget.checked)}
                    />
                    <span>Auto instructions</span>
                </label>
            </div>
        </div>
    );
}

export function Sidebar({
    actions,
    viewState,
    sidebarRef,
}: AppProps & { sidebarRef?: Ref<HTMLElement> }) {
    const { activity } = viewState;
    const isDarkTheme = viewState.uiPreferences.theme === 'dark';
    const nextThemeLabel = isDarkTheme ? 'Switch to light mode' : 'Switch to dark mode';

    return (
        <aside className="sidebar" ref={sidebarRef}>
            <div className="sidebar-scroll">
                <div className="sidebar-header">
                    <div className="brand-row">
                        <AboutTitle />
                        <button
                            id="theme-toggle"
                            className="theme-toggle"
                            type="button"
                            data-theme={viewState.uiPreferences.theme}
                            aria-label={nextThemeLabel}
                            title={nextThemeLabel}
                            aria-pressed={isDarkTheme}
                            onClick={actions.onThemeToggle}
                        >
                            <span className="theme-toggle-icon" aria-hidden="true">{isDarkTheme ? '☀️' : '🌙'}</span>
                        </button>
                    </div>
                </div>

                <ApiSettingsCard actions={actions} apiSettings={viewState.apiSettings} />
                <PersonaPromptCard actions={actions} promptEditor={viewState.promptEditor} />
                <GenerationParamsCard actions={actions} generationParams={viewState.generationParams} />
                <BatchModeCard actions={actions} activity={activity} batchSettings={viewState.batchSettings} />
            </div>
            <div className="sidebar-batch-actions">
                <button
                    id="batch-start-btn"
                    className={`btn btn-magic pulse-hover${activity.isBatchResume ? ' btn-resume' : ''}`}
                    type="button"
                    onClick={actions.onBatchStart}
                >
                    {activity.batchStartLabel}
                </button>
                <button id="batch-stop-btn" className="btn btn-danger" type="button" onClick={actions.onBatchStop}>
                    {activity.batchStopLabel}
                </button>
            </div>
        </aside>
    );
}
