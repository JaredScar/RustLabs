import { NgTemplateOutlet } from '@angular/common';
import { afterNextRender, Component, computed, ElementRef, inject, signal, viewChild } from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { I18nService, TranslatePipe } from './i18n';

interface StudioSource {
  name: string;
  kind: string;
  visible: boolean;
  locked: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
}

interface FeedNote {
  id: number;
  at: number;
  text: string;
}

type DockSide = 'left' | 'right';
type LayoutZone = 'stage' | 'feed' | 'row' | 'side' | 'off';
type LayoutElement = 'display' | 'feed' | 'chat' | 'mixer' | 'scenes' | 'sources' | 'preview';

interface StudioLayout {
  id: string;
  name: string;
  side: DockSide;
  stacked: boolean;
  zones: Record<LayoutElement, LayoutZone>;
}

const LAYOUT_ELEMENTS: LayoutElement[] = ['display', 'feed', 'chat', 'mixer', 'scenes', 'sources', 'preview'];
const ROW_ORDER: LayoutElement[] = ['scenes', 'sources', 'mixer', 'preview', 'chat', 'feed'];
const SIDE_ORDER: LayoutElement[] = ['preview', 'scenes', 'sources', 'mixer', 'feed', 'chat'];

function defaultZones(): Record<LayoutElement, LayoutZone> {
  return {
    display: 'stage',
    feed: 'feed',
    chat: 'off',
    mixer: 'row',
    scenes: 'row',
    sources: 'row',
    preview: 'off',
  };
}

function homeZone(key: LayoutElement): LayoutZone {
  if (key === 'display') {
    return 'stage';
  }
  if (key === 'feed') {
    return 'feed';
  }
  if (key === 'chat' || key === 'preview') {
    return 'side';
  }
  return 'row';
}

function zoneAllows(key: LayoutElement, zone: LayoutZone): boolean {
  if (zone === 'off') {
    return true;
  }
  const allowed: Record<LayoutElement, LayoutZone[]> = {
    display: ['stage'],
    feed: ['feed', 'side'],
    chat: ['side', 'row'],
    mixer: ['row', 'side'],
    scenes: ['row', 'side'],
    sources: ['row', 'side'],
    preview: ['stage', 'row', 'side'],
  };
  return allowed[key].includes(zone);
}

const LAYOUT_STORAGE = 'rustlabs-layouts';

function defaultLayout(): StudioLayout {
  return {
    id: 'editor',
    name: 'Editor',
    side: 'right',
    stacked: false,
    zones: defaultZones(),
  };
}

function layoutFlag(value: unknown, fallback: boolean): boolean {
  return typeof value === 'boolean' ? value : fallback;
}

function normalizeLayout(value: unknown): StudioLayout | null {
  if (!value || typeof value !== 'object') {
    return null;
  }
  const raw = value as Record<string, unknown>;
  const id = raw['id'];
  const name = raw['name'];
  if (typeof id !== 'string' || typeof name !== 'string' || !name.trim()) {
    return null;
  }
  const side: DockSide = raw['side'] === 'left' ? 'left' : 'right';
  return {
    id,
    name: name.trim().slice(0, 32),
    side,
    stacked: layoutFlag(raw['stacked'], false),
    zones: zonesFrom(raw),
  };
}

function zonesFrom(raw: Record<string, unknown>): Record<LayoutElement, LayoutZone> {
  const stored = raw['zones'];
  if (stored && typeof stored === 'object') {
    const next = defaultZones();
    const record = stored as Record<string, unknown>;
    for (const key of LAYOUT_ELEMENTS) {
      const zone = record[key];
      if (zone === 'stage' || zone === 'feed' || zone === 'row' || zone === 'side' || zone === 'off') {
        next[key] = zoneAllows(key, zone) ? zone : 'off';
      }
    }
    return next;
  }
  const on = (key: string, fallback: boolean) => layoutFlag(raw[key], fallback);
  const stock =
    raw['side'] !== 'left' &&
    raw['side'] !== 'right' &&
    !layoutFlag(raw['stacked'], false) &&
    on('display', true) &&
    on('feed', true) &&
    on('scenes', true) &&
    on('sources', true) &&
    on('mixer', true) &&
    !on('chat', false);
  if (stock) {
    return defaultZones();
  }
  return {
    display: on('display', true) ? 'stage' : 'off',
    feed: on('feed', true) ? 'feed' : 'off',
    scenes: on('scenes', true) ? 'row' : 'off',
    sources: on('sources', true) ? 'row' : 'off',
    mixer: on('mixer', true) ? 'row' : 'off',
    chat: on('chat', false) ? 'side' : 'off',
    preview: 'off',
  };
}

function matchEditorLayout(layout: StudioLayout): StudioLayout {
  const zones = layout.zones;
  const stockSideChat =
    layout.side === 'right' &&
    !layout.stacked &&
    zones.display === 'stage' &&
    zones.feed === 'feed' &&
    zones.chat === 'side' &&
    zones.mixer === 'row' &&
    zones.scenes === 'row' &&
    zones.sources === 'row' &&
    zones.preview === 'off';
  if (!stockSideChat) {
    return layout;
  }
  return { ...layout, zones: { ...zones, chat: 'off' } };
}

function readLayoutStore(): { current: string; layouts: StudioLayout[] } {
  const fallback = { current: 'editor', layouts: [defaultLayout()] };
  try {
    const raw = localStorage.getItem(LAYOUT_STORAGE);
    if (!raw) {
      return fallback;
    }
    const parsed = JSON.parse(raw) as { current?: unknown; layouts?: unknown };
    if (!Array.isArray(parsed.layouts)) {
      return fallback;
    }
    const layouts = parsed.layouts
      .map(normalizeLayout)
      .filter((item): item is StudioLayout => item !== null)
      .map(matchEditorLayout)
      .slice(0, 8);
    if (layouts.length === 0) {
      return fallback;
    }
    const current =
      typeof parsed.current === 'string' && layouts.some((item) => item.id === parsed.current)
        ? parsed.current
        : layouts[0].id;
    return { current, layouts };
  } catch {
    return fallback;
  }
}

interface AudioChannel {
  name: string;
  muted: boolean;
  volume: number;
  monitor: string;
  syncMs: number;
}

interface StudioHealth {
  reconnecting: boolean;
  droppedFrames: number;
  outputFrames: number;
  message: string | null;
}

interface FieldOption {
  label: string;
  value: string;
}

interface SourceField {
  name: string;
  label: string;
  kind: string;
  value: string;
  min: number | null;
  max: number | null;
  step: number | null;
  suffix: string | null;
  options: FieldOption[];
}

interface SourceTransform {
  x: number;
  y: number;
  scaleX: number;
  scaleY: number;
  rotation: number;
  cropLeft: number;
  cropTop: number;
  cropRight: number;
  cropBottom: number;
  locked: boolean;
}

interface AppliedFilter {
  name: string;
  id: string;
  fields: SourceField[];
}

interface FilterChoice {
  id: string;
  label: string;
}

interface SourceInspector {
  name: string;
  kind: string;
  transform: SourceTransform | null;
  fields: SourceField[];
  filters: AppliedFilter[];
  availableFilters: FilterChoice[];
}

interface AudioLevel {
  name: string;
  level: number;
}

interface StudioSnapshot {
  scenes: string[];
  sceneName: string;
  programScene: string;
  studioMode: boolean;
  sources: StudioSource[];
  audio: AudioChannel[];
  recording: boolean;
  streaming: boolean;
  recordingPath: string | null;
  canvasWidth: number;
  canvasHeight: number;
}

@Component({
  selector: 'app-root',
  imports: [NgTemplateOutlet, TranslatePipe],
  templateUrl: './app.html',
  styleUrl: './app.css',
})
export class App {
  private readonly preview = viewChild.required<ElementRef<HTMLElement>>('preview');
  protected readonly i18n = inject(I18nService);
  protected readonly kinds = [
    { id: 'display', label: 'Display', hint: 'A monitor' },
    { id: 'window', label: 'Window', hint: 'One app window' },
    { id: 'game', label: 'Game', hint: 'A game window' },
    { id: 'text', label: 'Text', hint: 'A title on the canvas' },
    { id: 'color', label: 'Color', hint: 'A lower-third bar' },
    { id: 'browser', label: 'Browser', hint: 'An alert or web page' },
    { id: 'image', label: 'Image', hint: 'A picture file' },
    { id: 'webcam', label: 'Webcam', hint: 'The first camera' },
    { id: 'media', label: 'Media', hint: 'A video or audio file' },
  ];

  protected readonly status = signal('Starting the studio…');
  protected readonly scenes = signal<string[]>([]);
  protected readonly sceneName = signal('Display');
  protected readonly sources = signal<StudioSource[]>([]);
  protected readonly audio = signal<AudioChannel[]>([]);
  protected readonly recording = signal(false);
  protected readonly streaming = signal(false);
  protected readonly server = signal('rtmp://127.0.0.1:1935');
  protected readonly streamKey = signal('live');
  protected readonly bitrate = signal(6000);
  protected readonly inspector = signal<SourceInspector | null>(null);
  protected readonly filterChoice = signal('');
  protected readonly filterNote = signal('');
  protected readonly levels = signal<Record<string, number>>({});
  protected readonly health = signal<StudioHealth>({
    reconnecting: false,
    droppedFrames: 0,
    outputFrames: 0,
    message: null,
  });
  protected readonly showSceneForm = signal(false);
  protected readonly sceneDraft = signal('');
  protected readonly picker = signal(false);
  protected readonly pendingDelete = signal<{ kind: 'source' | 'scene'; name: string } | null>(
    null,
  );
  protected readonly draftKind = signal('');
  protected readonly sourceName = signal('');
  protected readonly detail = signal('');
  protected readonly choices = signal<string[]>([]);
  protected readonly choicesLoading = signal(false);
  private windowLookup = 0;
  protected readonly fontFaces = [
    'Segoe UI',
    'Arial',
    'Calibri',
    'Cambria',
    'Candara',
    'Comic Sans MS',
    'Consolas',
    'Constantia',
    'Corbel',
    'Courier New',
    'Georgia',
    'Impact',
    'Tahoma',
    'Times New Roman',
    'Trebuchet MS',
    'Verdana',
  ];
  protected readonly colorSwatches = [
    '#ffffff',
    '#000000',
    '#ff4d4d',
    '#ffd15c',
    '#3ddc84',
    '#7ec8ff',
  ];
  protected readonly dialogError = signal('');
  protected readonly selected = signal('');
  private seenSelection = 0;
  private awaitingFocus = false;
  private dragSettled = true;
  protected readonly maximized = signal(true);
  protected readonly layoutsPulse = signal(false);
  private readonly layoutStore = readLayoutStore();
  protected readonly layouts = signal<StudioLayout[]>(this.layoutStore.layouts);
  protected readonly layoutId = signal(this.layoutStore.current);
  protected readonly layout = computed(
    () => this.layouts().find((item) => item.id === this.layoutId()) ?? this.layouts()[0],
  );
  protected readonly layoutSlots = computed(() =>
    Array.from({ length: Math.max(0, 8 - this.layouts().length) }, (_, index) => index),
  );
  protected readonly namingLayout = signal(false);
  protected readonly layoutDraft = signal('');
  protected readonly layoutElements: { key: LayoutElement; label: string }[] = [
    { key: 'display', label: 'Editor display' },
    { key: 'feed', label: 'Mini feed' },
    { key: 'chat', label: 'Chat' },
    { key: 'mixer', label: 'Audio mixer' },
    { key: 'scenes', label: 'Scene selector' },
    { key: 'sources', label: 'Source selector' },
    { key: 'preview', label: 'Stream preview' },
  ];
  protected readonly rowKeys = computed(() => ROW_ORDER.filter((key) => this.layout().zones[key] === 'row'));
  protected readonly sideKeys = computed(() => SIDE_ORDER.filter((key) => this.layout().zones[key] === 'side'));
  protected readonly liveChat = computed(
    () => this.page() === 'editor' && this.streaming() && this.layout().zones.chat !== 'side',
  );
  protected readonly leftColumn = computed(() =>
    this.page() === 'editor' && this.layout().side === 'left' ? this.sideKeys() : [],
  );
  protected readonly rightColumn = computed(() => {
    if (this.page() !== 'editor') {
      return [];
    }
    const placed = this.layout().side === 'right' ? this.sideKeys() : [];
    return this.liveChat() ? [...placed, 'chat' as LayoutElement] : placed;
  });
  protected readonly splitLiveChat = computed(
    () => this.leftColumn().length > 0 && this.liveChat(),
  );
  protected readonly columnKeys = computed(() =>
    this.splitLiveChat() ? this.leftColumn() : this.rightColumn().length > 0 ? this.rightColumn() : this.leftColumn(),
  );
  protected readonly dockRowKeys = computed(() =>
    this.rowKeys().filter((key) => !(this.liveChat() && key === 'chat')),
  );
  protected readonly dropZone = signal<LayoutZone | ''>('');
  private suppressLayoutClick = false;
  protected readonly overlayQuery = signal('');
  protected readonly overlayHelp = signal(false);
  protected readonly overlayThemes = [
    { id: 'ridge', name: 'Ridge', template: 'gameplay', art: 'ridge', detail: 'Display, title, camera' },
    { id: 'lamp', name: 'Lamp', template: 'chatting', art: 'lamp', detail: 'Backdrop, topic, camera' },
    { id: 'hold', name: 'Hold', template: 'starting', art: 'hold', detail: 'Holding screen' },
  ];
  protected readonly overlayResults = computed(() => {
    const query = this.overlayQuery().trim().toLowerCase();
    if (!query) {
      return this.overlayThemes;
    }
    return this.overlayThemes.filter((theme) => `${theme.name} ${theme.detail}`.toLowerCase().includes(query));
  });
  protected readonly page = signal<'editor' | 'layouts' | 'overlays'>('editor');
  protected readonly settingsOpen = signal(false);
  protected readonly settingsSection = signal('General');
  protected readonly confirmLive = signal(true);
  protected readonly replaySeconds = signal(30);
  protected readonly settingSections = [
    'General',
    'Multistreaming',
    'Stream',
    'Output',
    'Video',
    'Audio',
    'Hotkeys',
    'Advanced',
    'Scene Collections',
    'Notifications',
    'Appearance',
    'Performance',
    'Mobile',
    'Game Overlay',
    'Virtual Webcam',
    'Get Support',
  ];
  protected readonly studioMode = signal(false);
  protected readonly programScene = signal('');
  protected readonly overlayUrl = signal('');
  protected readonly feed = signal<FeedNote[]>([]);
  protected readonly feedHeld = signal(false);
  protected readonly clock = signal(Date.now());
  private feedId = 0;
  private sendPreview = (): void => undefined;
  private readonly appWindow = getCurrentWindow();
  protected readonly visualSources = computed(() => this.sources().slice().reverse());

  constructor() {
    this.persistLayouts();
    afterNextRender(() => {
      const element = this.preview().nativeElement;
      // Bounds calls finish on the UI thread in arrival order only if one is
      // in flight. A hide that lands after a show leaves the video hidden.
      let busy = false;
      let again = false;
      const send = () => {
        if (busy) {
          again = true;
          return;
        }
        const rect = element.getBoundingClientRect();
        const away =
          this.page() !== 'editor' ||
          this.picker() ||
          this.settingsOpen() ||
          this.pendingDelete() !== null;
        const hideDisplay = this.layout().zones.display !== 'stage';
        if (!away && !hideDisplay && (rect.width < 8 || rect.height < 8)) {
          return;
        }
        busy = true;
        invoke('set_preview_bounds', {
          x: rect.x,
          y: rect.y,
          width: away || hideDisplay ? 0 : rect.width,
          height: away || hideDisplay ? 0 : rect.height,
        })
          .catch((error: unknown) => this.status.set(this.message(error)))
          .finally(() => {
            busy = false;
            if (again) {
              again = false;
              send();
            }
          });
      };
      this.sendPreview = send;
      void this.refresh();
      send();
      requestAnimationFrame(send);
      window.setTimeout(send, 250);
      window.setTimeout(send, 800);
      const observer = new ResizeObserver(send);
      observer.observe(element);
      // The 16:9 monitor can slide sideways when the inspector opens without
      // changing its own size. Follow the frame that actually resizes.
      const frame = element.closest('.frame');
      const canvas = element.closest('.canvas');
      const stage = element.closest('.stage');
      if (frame) {
        observer.observe(frame);
      }
      if (canvas && canvas !== frame) {
        observer.observe(canvas);
      }
      if (stage) {
        observer.observe(stage);
      }
      window.addEventListener('resize', send);
      this.syncMaximized();
      void this.appWindow.onResized(() => this.syncMaximized());
      window.setInterval(() => this.pollLevels(), 100);
      window.setInterval(() => this.pollSelection(), 200);
      window.setInterval(() => this.pollHealth(), 1000);
      window.setInterval(() => this.clock.set(Date.now()), 15000);
      window.addEventListener('keydown', (event) => this.onKey(event));
    });
  }

  protected levelOf(name: string): string {
    return `${Math.round((this.levels()[name] ?? 0) * 100)}%`;
  }

  protected undoEdit(): void {
    invoke('undo')
      .then(() => this.afterEdit())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected redoEdit(): void {
    invoke('redo')
      .then(() => this.afterEdit())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected healthLine(): string {
    const health = this.health();
    if (health.message) {
      return health.message;
    }
    if (health.reconnecting) {
      return this.i18n.t('Reconnecting');
    }
    return `${this.i18n.t('Dropped frames')} ${health.droppedFrames}`;
  }

  protected monitorOf(name: string): string {
    return this.audio().find((channel) => channel.name === name)?.monitor ?? 'off';
  }

  protected syncOf(name: string): number {
    return this.audio().find((channel) => channel.name === name)?.syncMs ?? 0;
  }

  protected setMonitor(name: string, mode: string): void {
    invoke('set_audio_monitor', { name, mode })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected setSync(name: string, syncMs: number): void {
    invoke('set_audio_sync', { name, sync_ms: syncMs })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected minimize(): void {
    void this.appWindow.minimize();
  }

  protected toggleMaximize(): void {
    void this.appWindow.toggleMaximize().then(() => this.syncMaximized());
  }

  protected closeWindow(): void {
    void this.appWindow.close();
  }

  protected showPage(page: 'editor' | 'layouts' | 'overlays'): void {
    this.page.set(page);
    if (page === 'layouts') {
      this.layoutsPulse.set(true);
      window.setTimeout(() => this.layoutsPulse.set(false), 700);
    }
    requestAnimationFrame(() => this.sendPreview());
    if (page === 'editor') {
      window.setTimeout(() => this.sendPreview(), 50);
      window.setTimeout(() => this.sendPreview(), 300);
    }
  }

  protected dockTracks(): string {
    const keys = this.dockRowKeys();
    if (this.layout().stacked || keys.length === 0) {
      return 'minmax(0, 1fr)';
    }
    const weight: Record<string, number> = {
      scenes: 0.92,
      sources: 1.02,
      mixer: 1.55,
      chat: 1.1,
      preview: 0.9,
      feed: 0.9,
    };
    return keys.map((key) => `minmax(0, ${weight[key] ?? 1}fr)`).join(' ');
  }

  protected elementOn(key: LayoutElement): boolean {
    return this.layout().zones[key] !== 'off';
  }

  protected placed(key: LayoutElement, zone: LayoutZone): boolean {
    return this.layout().zones[key] === zone;
  }

  protected layoutHasSide(item: StudioLayout): boolean {
    return (Object.values(item.zones) as LayoutZone[]).includes('side');
  }

  protected elementLabel(key: LayoutElement): string {
    return this.layoutElements.find((item) => item.key === key)?.label ?? key;
  }

  protected sideDockLabels(): string[] {
    return this.keysIn(this.layout(), 'side')
      .filter((key) => key !== 'chat')
      .map((key) => this.elementLabel(key));
  }

  protected keysIn(item: StudioLayout, zone: LayoutZone): LayoutElement[] {
    const order = zone === 'side' ? SIDE_ORDER : zone === 'row' ? ROW_ORDER : LAYOUT_ELEMENTS;
    return order.filter((key) => item.zones[key] === zone);
  }

  protected chooseLayout(id: string): void {
    if (!this.layouts().some((item) => item.id === id)) {
      return;
    }
    this.layoutId.set(id);
    this.persistLayouts();
    this.followLayout();
  }

  protected setDockSide(side: DockSide): void {
    this.patchLayout({ side });
  }

  protected setDockStacked(stacked: boolean): void {
    this.patchLayout({ stacked });
  }

  protected toggleLayoutElement(key: LayoutElement): void {
    if (this.suppressLayoutClick) {
      this.suppressLayoutClick = false;
      return;
    }
    const zones = { ...this.layout().zones };
    zones[key] = zones[key] === 'off' ? homeZone(key) : 'off';
    this.patchLayout({ zones });
  }

  protected dragElement(key: LayoutElement, event: DragEvent): void {
    this.suppressLayoutClick = true;
    event.dataTransfer?.setData('text/plain', key);
    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = 'move';
    }
  }

  protected allowLayoutDrop(zone: LayoutZone, event: DragEvent): void {
    event.preventDefault();
    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = 'move';
    }
    this.dropZone.set(zone);
  }

  protected leaveLayoutDrop(zone: LayoutZone): void {
    if (this.dropZone() === zone) {
      this.dropZone.set('');
    }
  }

  protected dropElement(zone: LayoutZone, event: DragEvent): void {
    event.preventDefault();
    this.dropZone.set('');
    const key = event.dataTransfer?.getData('text/plain') as LayoutElement;
    if (!LAYOUT_ELEMENTS.includes(key) || !zoneAllows(key, zone)) {
      return;
    }
    this.patchLayout({ zones: { ...this.layout().zones, [key]: zone } });
  }

  protected outputLine(): string {
    if (this.streaming()) {
      return this.i18n.t('Live output');
    }
    if (this.recording()) {
      return this.i18n.t('Recording');
    }
    return this.i18n.t('The editor display is the stream output.');
  }

  protected startLayout(): void {
    if (this.layouts().length >= 8) {
      this.note('Eight layouts is the limit.');
      return;
    }
    this.layoutDraft.set('');
    this.namingLayout.set(true);
  }

  protected addLayout(event: Event): void {
    event.preventDefault();
    const name = this.layoutDraft().trim();
    if (!name) {
      return;
    }
    if (this.layouts().length >= 8) {
      this.note('Eight layouts is the limit.');
      return;
    }
    const next: StudioLayout = { ...this.layout(), id: `layout-${Date.now()}`, name: name.slice(0, 32) };
    this.layouts.update((items) => [...items, next]);
    this.layoutId.set(next.id);
    this.layoutDraft.set('');
    this.namingLayout.set(false);
    this.persistLayouts();
    this.note(`Added layout ${next.name}`);
  }

  protected removeLayout(): void {
    const items = this.layouts();
    if (items.length < 2) {
      return;
    }
    const current = this.layout();
    const next = items.filter((item) => item.id !== current.id);
    this.layouts.set(next);
    this.layoutId.set(next[0].id);
    this.persistLayouts();
    this.followLayout();
    this.note(`Removed layout ${current.name}`);
  }

  protected saveLayout(): void {
    this.persistLayouts();
    const name = this.layout().name;
    this.showPage('editor');
    this.note(`Saved layout ${name}`);
  }

  private patchLayout(patch: Partial<StudioLayout>): void {
    const id = this.layoutId();
    this.layouts.update((items) => items.map((item) => (item.id === id ? { ...item, ...patch } : item)));
    this.persistLayouts();
    this.followLayout();
  }

  private persistLayouts(): void {
    try {
      localStorage.setItem(
        LAYOUT_STORAGE,
        JSON.stringify({ current: this.layoutId(), layouts: this.layouts() }),
      );
    } catch {
      this.status.set('This layout applies now, but it could not be saved on this PC.');
    }
  }

  private followLayout(): void {
    requestAnimationFrame(() => this.sendPreview());
  }

  protected note(text: string): void {
    if (this.feedHeld()) {
      return;
    }
    const item = { id: ++this.feedId, at: Date.now(), text };
    this.feed.update((items) => [item, ...items].slice(0, 12));
  }

  protected clearFeed(): void {
    this.feed.set([]);
  }

  protected focusMixer(): void {
    const channel = this.audio()[0];
    if (channel) {
      this.selectSource(channel.name);
    }
  }

  protected ago(at: number): string {
    const seconds = Math.max(0, Math.round((this.clock() - at) / 1000));
    if (seconds < 45) {
      return this.i18n.t('just now');
    }
    const minutes = Math.round(seconds / 60);
    if (minutes < 60) {
      return minutes === 1 ? this.i18n.t('1 minute') : `${minutes} ${this.i18n.t('minutes')}`;
    }
    const hours = Math.round(minutes / 60);
    if (hours < 36) {
      return hours === 1 ? this.i18n.t('1 hour') : `${hours} ${this.i18n.t('hours')}`;
    }
    const days = Math.round(hours / 24);
    if (days < 26) {
      return days === 1 ? this.i18n.t('1 day') : `${days} ${this.i18n.t('days')}`;
    }
    const months = Math.max(1, Math.round(days / 30));
    return months === 1 ? 'a month' : `${months} months`;
  }

  protected setDual(): void {
    this.note('Dual output needs a second canvas, so it stays off.');
    this.status.set('Dual output needs a second canvas.');
  }

  protected openSettings(section = 'General'): void {
    this.settingsSection.set(section);
    this.settingsOpen.set(true);
    this.sendPreview();
  }

  protected closeSettings(): void {
    this.settingsOpen.set(false);
    this.sendPreview();
  }

  protected openPicker(): void {
    this.dialogError.set('');
    this.picker.set(true);
    this.sendPreview();
  }

  protected closePicker(): void {
    this.picker.set(false);
    this.sendPreview();
  }

  protected setStudio(enabled: boolean): void {
    invoke('set_studio_mode', { enabled })
      .then(() => {
        this.note(enabled ? 'Turned studio mode on' : 'Turned studio mode off');
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected cutProgram(): void {
    invoke('cut_to_program')
      .then(() => {
        this.note(`Cut ${this.sceneName()} to program`);
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected toggleLock(source: StudioSource): void {
    invoke('set_source_locked', { name: source.name, locked: !source.locked })
      .then(() => {
        this.note(source.locked ? `Unlocked ${source.name}` : `Locked ${source.name}`);
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected saveOverlay(): void {
    invoke('set_overlay_url', { url: this.overlayUrl() })
      .then(() => {
        this.note(
          this.overlayUrl().trim() ? 'Updated the alert box' : 'Hid the alert box',
        );
        this.showPage('editor');
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected testWidgets(): void {
    invoke('test_overlay')
      .then(() => this.note('Reloaded the alert box'))
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected dbText(volume: number): string {
    if (volume <= 0.001) {
      return '-inf dB';
    }
    return `${(20 * Math.log10(volume)).toFixed(1)} dB`;
  }

  protected kindPath(kind: string, name = ''): string {
    switch (kind) {
      case 'display':
        return 'M3.5 5h17v11h-17zM8 19.5h8M12 16v3.5';
      case 'window':
        return 'M3.5 4.5h17v15h-17zM3.5 8.5h17';
      case 'game':
        return 'M7 10h10a2 2 0 0 1 2 2v1.2a2 2 0 0 1-2 2h-1l-1.6 1.8h-4.8L8 15.2H7a2 2 0 0 1-2-2V12a2 2 0 0 1 2-2zM8.2 13h2.4M9.4 11.8v2.4M15.2 12.4h.1M16.8 13.6h.1';
      case 'text':
        return 'M6 5h12M12 5v14';
      case 'color':
        return 'M5 5h14v14H5z';
      case 'browser':
        return 'M4 5h16v14H4zM4 9h16M8 7h.1M11 7h.1';
      case 'image':
        return 'M4 5h16v14H4zM4 15l4-4 3 3 3.5-3.5L20 15M8.5 9.2h.1';
      case 'webcam':
        return 'M4 8h9l3.5-2.2v12.4L13 16H4z';
      case 'media':
        return 'M5 5h14v14H5zM10 8.5v7l6-3.5z';
      case 'audio':
        return this.audioPath(name);
      default:
        return 'M12 4.5a7.5 7.5 0 1 0 .01 0z';
    }
  }

  private audioPath(name: string): string {
    if (/mic/i.test(name)) {
      return 'M9 4.5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0zM6.5 11a5.5 5.5 0 0 0 11 0M12 16.5V20M9 20h6';
    }
    if (/desktop|speaker|system/i.test(name)) {
      return 'M4 9.5h3.2L11 6v12l-3.8-3.5H4zM14.5 9.2a4 4 0 0 1 0 5.6M17.2 7a7 7 0 0 1 0 10';
    }
    return 'M4 14V10M8 17V7M12 19V5M16 17V7M20 14V10';
  }

  private syncMaximized(): void {
    this.appWindow
      .isMaximized()
      .then((value) => this.maximized.set(value))
      .catch(() => undefined);
  }

  protected sceneTone(name: string): string {
    let hash = 0;
    for (const char of name) {
      hash = (hash * 33 + char.charCodeAt(0)) >>> 0;
    }
    const hue = hash % 360;
    return `linear-gradient(150deg, hsl(${hue} 46% 46%), hsl(${(hue + 36) % 360} 38% 16%))`;
  }

  protected kindLabel(kind: string): string {
    if (kind === 'audio') {
      return 'Audio';
    }
    return this.kinds.find((item) => item.id === kind)?.label ?? kind;
  }

  protected setLanguage(language: string): void {
    this.i18n.setLanguage(language === 'de' ? 'de' : 'en');
  }

  protected percent(volume: number): number {
    return Math.round(volume * 100);
  }

  protected numberValue(event: Event): number {
    return Number((event.target as HTMLInputElement).value);
  }

  protected textValue(event: Event): string {
    return (event.target as HTMLInputElement).value;
  }

  protected boolValue(event: Event): boolean {
    return (event.target as HTMLInputElement).checked;
  }

  protected shortName(name: string): string {
    return name.replace(' Audio', '');
  }

  protected needsDetail(): boolean {
    return ['window', 'game', 'text', 'browser', 'image', 'media'].includes(this.draftKind());
  }

  protected detailLabel(): string {
    switch (this.draftKind()) {
      case 'text':
        return 'Text';
      case 'browser':
        return 'Page URL';
      case 'image':
        return 'Image file';
      case 'media':
        return 'Media file';
      default:
        return 'Detail';
    }
  }

  protected chooseKind(kind: string): void {
    this.draftKind.set(kind);
    this.dialogError.set('');
    this.detail.set('');
    this.choices.set([]);
    const label = this.kindLabel(kind);
    this.sourceName.set(label);
    const lookup = ++this.windowLookup;
    if (kind !== 'window' && kind !== 'game') {
      this.choicesLoading.set(false);
      return;
    }
    this.choicesLoading.set(true);
    const command = kind === 'game' ? 'list_games' : 'list_windows';
    invoke<string[]>(command)
      .then((titles) => {
        if (lookup === this.windowLookup) {
          this.choices.set(titles);
        }
      })
      .catch((error: unknown) => {
        if (lookup === this.windowLookup) {
          this.dialogError.set(this.message(error));
        }
      })
      .finally(() => {
        if (lookup === this.windowLookup) {
          this.choicesLoading.set(false);
        }
      });
  }

  protected confirmSource(event: Event): void {
    event.preventDefault();
    invoke('add_source', {
      kind: this.draftKind(),
      name: this.sourceName(),
      detail: this.detail(),
    })
      .then(() => {
        this.draftKind.set('');
        this.closePicker();
        return this.refresh();
      })
      .catch((error: unknown) => this.dialogError.set(this.message(error)));
  }

  protected createScene(event: Event): void {
    event.preventDefault();
    invoke('create_scene', { name: this.sceneDraft() })
      .then(() => {
        this.sceneDraft.set('');
        this.showSceneForm.set(false);
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected switchScene(name: string): void {
    invoke('switch_scene', { name })
      .then(() => {
        this.note(
          this.studioMode() ? `Previewing ${name}` : `Switched to ${name}`,
        );
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected duplicateScene(name = this.sceneName()): void {
    invoke('duplicate_scene', { name })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected useTemplate(template: string): void {
    invoke('apply_template', { template })
      .then(() => {
        this.showPage('editor');
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected selectSource(name: string): void {
    this.selected.set(name);
    this.loadInspector(name);
    this.focusSource(name);
  }

  protected closeInspector(): void {
    this.selected.set('');
    this.inspector.set(null);
    this.focusSource('');
  }

  protected fontOf(value: string): { face: string; style: string; size: number; flags: number } {
    try {
      const parsed = JSON.parse(value) as {
        face?: string;
        style?: string;
        size?: number;
        flags?: number;
      };
      return {
        face: parsed.face || 'Segoe UI',
        style: parsed.style || '',
        size: parsed.size || 48,
        flags: parsed.flags || 0,
      };
    } catch {
      return { face: 'Segoe UI', style: '', size: 48, flags: 0 };
    }
  }

  protected fontChoices(value: string): string[] {
    const face = this.fontOf(value).face;
    return this.fontFaces.includes(face) ? this.fontFaces : [face, ...this.fontFaces];
  }

  protected fontBold(value: string): boolean {
    return (this.fontOf(value).flags & 1) !== 0;
  }

  protected setFont(
    field: SourceField,
    patch: { face?: string; size?: number; bold?: boolean },
  ): void {
    const font = this.fontOf(field.value);
    if (patch.face) {
      font.face = patch.face;
    }
    if (patch.size !== undefined) {
      if (!Number.isFinite(patch.size)) {
        return;
      }
      const size = Math.round(patch.size);
      if (size < 8 || size > 256) {
        return;
      }
      font.size = size;
    }
    if (patch.bold !== undefined) {
      font.flags = patch.bold ? font.flags | 1 : font.flags & ~1;
      const italic = (font.flags & 2) !== 0;
      font.style = patch.bold ? (italic ? 'Bold Italic' : 'Bold') : italic ? 'Italic' : 'Regular';
    }
    this.setField(field.name, JSON.stringify(font), true);
  }

  protected obsColorHex(value: string): string {
    const color = Number(value) >>> 0;
    const channel = (part: number) => part.toString(16).padStart(2, '0');
    return `#${channel(color & 0xff)}${channel((color >>> 8) & 0xff)}${channel((color >>> 16) & 0xff)}`;
  }

  protected obsAlphaPercent(value: string): number {
    return Math.round((((Number(value) >>> 0) >>> 24) / 255) * 100);
  }

  protected setObsColor(field: SourceField, hex: string): void {
    this.setField(field.name, this.mixObsColor(field.value, hex, null), true);
  }

  protected setObsAlpha(field: SourceField, percent: number): void {
    if (!Number.isFinite(percent)) {
      return;
    }
    this.setField(field.name, this.mixObsColor(field.value, null, percent), true);
  }

  private mixObsColor(previous: string, hex: string | null, percent: number | null): string {
    const current = Number(previous) >>> 0;
    const body = (hex ?? this.obsColorHex(previous)).replace('#', '');
    const red = Number.parseInt(body.slice(0, 2), 16) || 0;
    const green = Number.parseInt(body.slice(2, 4), 16) || 0;
    const blue = Number.parseInt(body.slice(4, 6), 16) || 0;
    const alpha =
      percent === null
        ? (current >>> 24) & 0xff
        : Math.max(0, Math.min(255, Math.round((percent / 100) * 255)));
    return String(((alpha << 24) | (blue << 16) | (green << 8) | red) >>> 0);
  }

  protected liveField(name: string, event: Event): void {
    this.setField(name, this.textValue(event), true);
  }

  protected liveNumber(name: string, event: Event): void {
    const value = this.numberValue(event);
    if (!Number.isFinite(value)) {
      return;
    }
    this.setField(name, String(value), true);
  }

  protected setField(name: string, value: string, live = false): void {
    const source = this.selected();
    if (!source) {
      return;
    }
    this.inspector.update((info) =>
      info
        ? {
            ...info,
            fields: info.fields.map((field) => (field.name === name ? { ...field, value } : field)),
          }
        : info,
    );
    const pending = invoke('set_source_field', { name: source, field: name, value });
    if (live) {
      pending.catch((error: unknown) => this.status.set(this.message(error)));
      return;
    }
    pending
      .then(() => this.loadInspector(source))
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected setTransform(patch: Partial<SourceTransform>): void {
    const current = this.inspector()?.transform;
    const source = this.selected();
    if (!current || !source) {
      return;
    }
    const next = { ...current, ...patch };
    this.inspector.update((info) => (info ? { ...info, transform: next } : info));
    invoke('set_source_transform', {
      name: source,
      x: next.x,
      y: next.y,
      scale_x: next.scaleX,
      scale_y: next.scaleY,
      rotation: next.rotation,
      crop_left: next.cropLeft,
      crop_top: next.cropTop,
      crop_right: next.cropRight,
      crop_bottom: next.cropBottom,
      locked: next.locked,
    }).catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected addFilter(picked: string): void {
    const source = this.selected();
    const choices = this.inspector()?.availableFilters ?? [];
    const filterId =
      choices.find((choice) => choice.id === picked)?.id ??
      choices.find((choice) => choice.label === picked)?.id ??
      choices.find((choice) => choice.id === this.filterChoice())?.id ??
      choices[0]?.id ??
      '';
    if (!source || !filterId) {
      this.filterNote.set('Choose a filter, then press Add.');
      return;
    }
    this.filterNote.set('');
    invoke<string>('add_source_filter', { name: source, filterId })
      .then((message) => {
        this.filterNote.set(message);
        this.note(message);
        return this.loadInspector(source);
      })
      .catch((error: unknown) => this.filterNote.set(this.message(error)));
  }

  protected removeFilter(filterName: string): void {
    const source = this.selected();
    if (!source) {
      return;
    }
    invoke('remove_source_filter', { name: source, filterName })
      .then(() => {
        this.filterNote.set(`Removed ${filterName}.`);
        this.note(`Removed ${filterName}`);
        return this.loadInspector(source);
      })
      .catch((error: unknown) => this.filterNote.set(this.message(error)));
  }

  protected setFilterField(filterName: string, fieldName: string, value: string): void {
    const source = this.selected();
    if (!source) {
      return;
    }
    this.inspector.update((info) =>
      info
        ? {
            ...info,
            filters: info.filters.map((filter) =>
              filter.name === filterName
                ? {
                    ...filter,
                    fields: filter.fields.map((field) =>
                      field.name === fieldName ? { ...field, value } : field,
                    ),
                  }
                : filter,
            ),
          }
        : info,
    );
    invoke('set_filter_field', {
      name: source,
      filterName,
      field: fieldName,
      value,
    }).catch((error: unknown) => this.filterNote.set(this.message(error)));
  }

  protected setFilterColor(filterName: string, field: SourceField, hex: string): void {
    this.setFilterField(filterName, field.name, this.mixObsColor(field.value, hex, null));
  }

  protected filterNumber(filterName: string, fieldName: string, event: Event): void {
    const value = this.numberValue(event);
    if (!Number.isFinite(value)) {
      return;
    }
    this.setFilterField(filterName, fieldName, String(value));
  }

  protected placeSource(placement: 'fit' | 'corner'): void {
    const name = this.selected();
    if (!name) {
      return;
    }
    invoke('place_source', { name, placement })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected moveSource(name: string, direction: 'up' | 'down'): void {
    invoke('move_source', { name, direction })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected askDeleteScene(name = this.sceneName()): void {
    if (!name) {
      return;
    }
    this.pendingDelete.set({ kind: 'scene', name });
    this.sendPreview();
  }

  protected askRemoveSource(name: string): void {
    this.pendingDelete.set({ kind: 'source', name });
    this.sendPreview();
  }

  protected cancelDelete(): void {
    this.pendingDelete.set(null);
    this.sendPreview();
  }

  protected confirmDelete(): void {
    const pending = this.pendingDelete();
    this.pendingDelete.set(null);
    this.sendPreview();
    if (!pending) {
      return;
    }
    if (pending.kind === 'scene') {
      this.deleteScene(pending.name);
    } else {
      this.removeSource(pending.name);
    }
  }

  protected deleteScene(name = this.sceneName()): void {
    invoke('delete_scene', { name })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected removeSource(name: string): void {
    invoke('remove_source', { name })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected toggleSource(name: string, visible: boolean): void {
    invoke('set_source_visible', { name, visible })
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected setMuted(name: string, muted: boolean): void {
    this.audio.update((channels) =>
      channels.map((channel) => (channel.name === name ? { ...channel, muted } : channel)),
    );
    invoke('set_audio_muted', { name, muted }).catch((error: unknown) =>
      this.status.set(this.message(error)),
    );
  }

  protected setVolume(name: string, value: string): void {
    const volume = Number(value) / 100;
    this.audio.update((channels) =>
      channels.map((channel) => (channel.name === name ? { ...channel, volume } : channel)),
    );
    invoke('set_audio_volume', { name, volume }).catch((error: unknown) =>
      this.status.set(this.message(error)),
    );
  }

  protected toggleRecord(): void {
    const command = this.recording() ? 'stop_recording' : 'start_recording';
    invoke<string | null>(command)
      .then((path) => {
        if (path) {
          this.status.set(`Recording to ${path}`);
        }
        return this.refresh();
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  protected toggleStream(): void {
    if (
      !this.streaming() &&
      this.confirmLive() &&
      !window.confirm(`Go live to ${this.server()}?`)
    ) {
      return;
    }
    const call = this.streaming()
      ? invoke('stop_stream')
      : invoke('start_stream', {
          server: this.server(),
          key: this.streamKey(),
          bitrate: this.bitrate(),
        });
    call
      .then(() => this.refresh())
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  private refresh(): Promise<void> {
    return invoke<StudioSnapshot>('studio_snapshot')
      .then((studio) => {
        this.scenes.set(studio.scenes);
        this.sceneName.set(studio.sceneName);
        this.programScene.set(studio.programScene);
        this.studioMode.set(studio.studioMode);
        this.sources.set(studio.sources);
        this.audio.set(studio.audio);
        this.recording.set(studio.recording);
        this.streaming.set(studio.streaming);
        requestAnimationFrame(() => this.sendPreview());
        const selected = this.selected();
        if (selected && !studio.sources.some((source) => source.name === selected)) {
          this.selected.set('');
          this.inspector.set(null);
          this.focusSource('');
        }
        if (studio.recording) {
          this.status.set(
            studio.recordingPath ? `Recording to ${studio.recordingPath}` : 'Recording',
          );
        } else if (studio.streaming) {
          this.status.set('Live');
        } else {
          this.status.set('Preview');
        }
      })
      .catch((error: unknown) => {
        this.status.set(this.message(error));
      });
  }

  private loadInspector(name: string): void {
    invoke<SourceInspector>('source_inspector', { name })
      .then((info) => {
        this.inspector.set(info);
        if (!this.filterChoice() && info.availableFilters.length > 0) {
          this.filterChoice.set(info.availableFilters[0].id);
        }
      })
      .catch((error: unknown) => this.status.set(this.message(error)));
  }

  private afterEdit(): Promise<void> {
    return this.refresh().then(() => {
      const name = this.selected();
      if (name) {
        this.loadInspector(name);
      }
    });
  }

  private focusSource(name: string): void {
    this.awaitingFocus = true;
    invoke<number>('focus_source', { name })
      .then((token) => {
        this.seenSelection = Math.max(this.seenSelection, token);
      })
      .catch((error: unknown) => this.status.set(this.message(error)))
      .finally(() => {
        this.awaitingFocus = false;
      });
  }

  private pollSelection(): void {
    if (this.page() !== 'editor' || this.awaitingFocus) {
      return;
    }
    invoke<[number, string, boolean]>('preview_selection')
      .then(([token, name, settled]) => {
        if (token < this.seenSelection) {
          return;
        }
        this.seenSelection = token;
        if (name !== this.selected()) {
          this.selected.set(name);
          if (name) {
            this.loadInspector(name);
          } else {
            this.inspector.set(null);
          }
        } else if (settled && !this.dragSettled && name) {
          this.loadInspector(name);
        }
        this.dragSettled = settled;
      })
      .catch(() => undefined);
  }

  private pollHealth(): void {
    if (!this.streaming()) {
      return;
    }
    invoke<StudioHealth>('studio_health')
      .then((health) => {
        this.health.set(health);
        if (health.reconnecting) {
          this.status.set('Reconnecting');
        } else if (health.message) {
          this.status.set(health.message);
        }
      })
      .catch(() => undefined);
  }

  private pollLevels(): void {
    invoke<AudioLevel[]>('audio_levels')
      .then((levels) => {
        const next: Record<string, number> = {};
        for (const level of levels) {
          next[level.name] = level.level;
        }
        this.levels.set(next);
      })
      .catch(() => undefined);
  }

  private onKey(event: KeyboardEvent): void {
    const target = event.target;
    if (
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement
    ) {
      return;
    }
    if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 'z') {
      return;
    }
    event.preventDefault();
    if (event.shiftKey) {
      this.redoEdit();
    } else {
      this.undoEdit();
    }
  }

  private message(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }
}
