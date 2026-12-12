import { Injectable, Pipe, PipeTransform, inject, signal } from '@angular/core';

export type Language = 'en' | 'de';

const GERMAN: Record<string, string> = {
  '0': '0',
  '1': '1',
  'Add': 'Hinzufügen',
  'Add a source': 'Quelle hinzufügen',
  'Add alert box': 'Alert-Box hinzufügen',
  'Add layout': 'Layout hinzufügen',
  'Alert box': 'Alert-Box',
  'Alert box URL': 'Alert-Box-URL',
  'Animated overlays and alerts for every stream': 'Animierte Overlays und Alerts für jeden Stream',
  'Audio': 'Audio',
  'Bold': 'Fett',
  'Cancel': 'Abbrechen',
  'Chat': 'Chat',
  'Chat is not connected to a channel.': 'Chat ist mit keinem Kanal verbunden.',
  'Choose one': 'Eine auswählen',
  'Confirm before going live': 'Vor dem Livegang bestätigen',
  'Corner': 'Ecke',
  'Crop B': 'Zuschnitt U',
  'Crop L': 'Zuschnitt L',
  'Crop R': 'Zuschnitt R',
  'Crop T': 'Zuschnitt O',
  'Current layout': 'Aktuelles Layout',
  'Cut': 'Schnitt',
  'Desktop and microphone appear here when the audio devices are available.':
    'Desktop-Audio und Mikrofon erscheinen hier, sobald die Audiogeräte verfügbar sind.',
  'Desktop and microphone use the Windows default devices. Levels are on the mixer.':
    'Desktop und Mikrofon verwenden die Standardgeräte. Pegel stehen im Mixer.',
  'Dock': 'Andocken',
  'Dock layout': 'Dock-Layout',
  'Dock position': 'Dock-Position',
  'Drag and drop to edit.': 'Zum Bearbeiten ziehen und ablegen.',
  'Dual Output': 'Duale Ausgabe',
  'Editor': 'Editor',
  'Editor display': 'Editor-Anzeige',
  'Elements': 'Elemente',
  'English': 'Englisch',
  'Filters': 'Filter',
  'Fit': 'Einpassen',
  'Headphones and stream': 'Kopfhörer und Stream',
  'Headphones only': 'Nur Kopfhörer',
  'Help': 'Hilfe',
  'Home': 'Start',
  'Kills': 'Kills',
  'Language': 'Sprache',
  'Layouts': 'Layouts',
  'Left': 'Links',
  'Lock': 'Sperren',
  'Mini Feed': 'Mini-Feed',
  'Mini feed': 'Mini-Feed',
  'Mixer': 'Mixer',
  'Monitor': 'Monitor',
  'Name': 'Name',
  'New': 'Neu',
  'No filters on this source.': 'Keine Filter auf dieser Quelle.',
  'No scene frames match that search.': 'Keine Szenenbilder passen zu dieser Suche.',
  'Off': 'Aus',
  'Overlays': 'Overlays',
  'Paste a browser-source URL. It is added to the scene you are editing.':
    'Füge eine Browser-Quellen-URL ein. Sie wird der Szene hinzugefügt, die du bearbeitest.',
  'Preview': 'Vorschau',
  'Program': 'Programm',
  'Properties': 'Eigenschaften',
  'Put a camera, a title, and an alert box on the scene you are editing.':
    'Setze eine Kamera, einen Titel und eine Alert-Box auf die Szene, die du bearbeitest.',
  'Recordings go to the Videos folder. Replay buffer is not running.':
    'Aufnahmen landen im Videos-Ordner. Der Replay-Puffer läuft nicht.',
  'Remove layout': 'Layout entfernen',
  'Replay duration': 'Replay-Dauer',
  'Right': 'Rechts',
  'Rotate': 'Drehen',
  'Round': 'Runden',
  'Save changes': 'Änderungen speichern',
  'Scale': 'Skalierung',
  'Scene': 'Szene',
  'Scene frames': 'Szenenbilder',
  'Scenes': 'Szenen',
  'Server': 'Server',
  'Settings': 'Einstellungen',
  'Single': 'Einfach',
  'Sources': 'Quellen',
  'Stacked': 'Gestapelt',
  'Stream': 'Stream',
  'Stream key': 'Stream-Schlüssel',
  'Studio Mode': 'Studiomodus',
  'Studio events show up here.': 'Studio-Ereignisse erscheinen hier.',
  'Sync (ms)': 'Sync (ms)',
  'Test widgets': 'Widgets testen',
  'The editor display is hidden in this layout.': 'Die Editor-Anzeige ist in diesem Layout ausgeblendet.',
  'This runtime has no filters to add.': 'Diese Runtime hat keine Filter zum Hinzufügen.',
  'Transform': 'Transformieren',
  'Video bitrate': 'Video-Bitrate',
  'X': 'X',
  'Y': 'Y',
  'now': 'jetzt',
  '✦': '✦',
  'Canvas is 1920×1080 at 60 fps. Hardware encoding is used when the GPU provides it.':
    'Leinwand ist 1920×1080 bei 60 fps. Hardware-Encoding wird genutzt, wenn die GPU es anbietet.',
  'Audio mixer': 'Audio-Mixer',
  'Scene selector': 'Szenenauswahl',
  'Source selector': 'Quellenauswahl',
  'Stream preview': 'Stream-Vorschau',
  'Advanced search': 'Erweiterte Suche',
  'Opacity': 'Deckkraft',
  'Font size': 'Schriftgröße',
  'Remove filter': 'Filter entfernen',
  'New scene': 'Neue Szene',
  'Scene name': 'Szenenname',
  'Duplicate': 'Duplizieren',
  'Delete': 'Löschen',
  'Add source': 'Quelle hinzufügen',
  'Unlock': 'Entsperren',
  'Audio settings': 'Audio-Einstellungen',
  'Search': 'Suche',
  'General': 'Allgemein',
  'Multistreaming': 'Multistreaming',
  'Output': 'Ausgabe',
  'Hotkeys': 'Tastenkürzel',
  'Advanced': 'Erweitert',
  'Scene Collections': 'Szenensammlungen',
  'Notifications': 'Benachrichtigungen',
  'Appearance': 'Darstellung',
  'Performance': 'Leistung',
  'Mobile': 'Mobil',
  'Game Overlay': 'Spiel-Overlay',
  'Virtual Webcam': 'Virtuelle Webcam',
  'Get Support': 'Support erhalten',
  'Add to': 'Hinzufügen zu',
  'Looking for': 'Suche nach',
  'games': 'Spielen',
  'windows': 'Fenstern',
  'The rest of the studio stays usable.': 'Der Rest des Studios bleibt nutzbar.',

  // Window controls and tooltips
  'Studio': 'Studio',
  'Undo': 'Rückgängig',
  'Redo': 'Wiederholen',
  'Minimize': 'Minimieren',
  'Restore': 'Wiederherstellen',
  'Maximize': 'Maximieren',
  'Close': 'Schließen',
  'Layout name': 'Layout-Name',
  'Move up': 'Nach oben',
  'Move down': 'Nach unten',
  'Remove': 'Entfernen',
  'Pause feed': 'Feed pausieren',
  'Clear feed': 'Feed leeren',

  // Source picker
  'Display': 'Bildschirm',
  'A monitor': 'Ein Monitor',
  'Window': 'Fenster',
  'One app window': 'Ein Anwendungsfenster',
  'Game': 'Spiel',
  'A game window': 'Ein Spielfenster',
  'Text': 'Text',
  'A title on the canvas': 'Ein Titel auf der Leinwand',
  'Color': 'Farbe',
  'A lower-third bar': 'Ein Bauchbinden-Balken',
  'Browser': 'Browser',
  'An alert or web page': 'Ein Alert oder eine Webseite',
  'Image': 'Bild',
  'A picture file': 'Eine Bilddatei',
  'Webcam': 'Webcam',
  'The first camera': 'Die erste Kamera',
  'Media': 'Medien',
  'A video or audio file': 'Eine Video- oder Audiodatei',

  // Dynamic status
  'Live output': 'Live-Ausgabe',
  'Recording': 'Aufnahme läuft',
  'The editor display is the stream output.': 'Die Editor-Anzeige ist die Stream-Ausgabe.',
  'Reconnecting': 'Verbinde neu',
  'Dropped frames': 'Verworfene Frames',
  'just now': 'gerade eben',
  '1 minute': '1 Minute',
  '1 hour': '1 Stunde',
  '1 day': '1 Tag',
  'minutes': 'Minuten',
  'hours': 'Stunden',
  'days': 'Tagen',
};

@Injectable({ providedIn: 'root' })
export class I18nService {
  readonly lang = signal<Language>(readLanguage());

  setLanguage(language: Language): void {
    try {
      localStorage.setItem('rustlabs.language', language);
    } catch {
      // Storage is optional.
    }
    this.lang.set(language);
  }

  toggle(): void {
    this.setLanguage(this.lang() === 'de' ? 'en' : 'de');
  }

  t(key: string): string {
    if (this.lang() === 'en') {
      return key;
    }
    return GERMAN[key] ?? key;
  }
}

@Pipe({ name: 't', standalone: true, pure: false })
export class TranslatePipe implements PipeTransform {
  private readonly i18n = inject(I18nService);

  transform(key: string): string {
    return this.i18n.t(key);
  }
}

function readLanguage(): Language {
  try {
    return localStorage.getItem('rustlabs.language') === 'de' ? 'de' : 'en';
  } catch {
    return 'en';
  }
}
