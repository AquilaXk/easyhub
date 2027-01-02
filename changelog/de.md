# Änderungsprotokoll

Wichtige Änderungen, die neuesten zuerst. Die Deploy-Pipeline verweigert einen Release, solange der Abschnitt „Unreleased“ leer ist, und versieht ihn mit der veröffentlichten Version.

## Unreleased

## v0.3.0 - 2027-01-02

### Hinzugefügt

- Mehrstufige Hintergrund-Komprimierung mit fortlaufenden Zusammenfassungen, zitierten aktiven Regeln, Forken laufender Sitzungen, Forken auf Nachrichtenebene, erneutem Anwenden nach Rückgängigmachen und Reparatur beschädigter Sitzungen hinzugefügt.
- Reines Rust-Lesen und PDF-Rendering für Hangul-Dateien (`.hwpx`/`.hwp`), Silero-VAD-Sprachaktivitätserkennung, benutzerdefinierte Cron-Zeitpläne sowie Werkzeuge zur Speicherprüfung und -bereinigung hinzugefügt.
- 16 MIT-Farbthema-Voreinstellungen, Optionen für die Unterhaltungsbreite (`default`, `wide`, `full`), Steuerung des Antwortstils, Inline-Mathematik mit einfachem Dollarzeichen und begrenztem KaTeX-LRU-Cache, 5-Schritte-Onboarding mit Ein-Klick-Doctor-Korrekturen sowie ein Benutzerhandbuch auf Englisch und Koreanisch hinzugefügt.
- Dateibasierte Mehrkonten-Speicherung für Antigravity `agy acp` mit kontingentbewusstem Fallback, Unterstützung für StepFun- und DeepSeek-Modelle, GPT-6.3-Aufwandsstufe `persistent` sowie optionales `PAGE_HOST`-Loopback-Proxying mit gestückeltem `206`-Range-Medienstreaming für gekoppelte Telefone hinzugefügt.

### Verbessert

- Transkript-Virtualisierung, inkrementelles Rendering, Zero-Copy-Terminalwiedergabe und O(1)-Lazy-Loop-Regex-Abgleich für große Dokumente wurden beschleunigt; gemeinsame Code-Graph-Caches wurden mit Keyset-Paginierung auf ein Drittel verkleinert.
- Worktree-Bereinigung in den Hintergrund verlagert, einschließlich Archivierung und Wiederherstellung nicht committeter Änderungen, Schutz eindeutiger gitignored-Dateien sowie vom Nutzer gestartete Prozesse entkoppelt, sodass sie App-Neustarts überdauern.
- Bidirektionale Bot-Übergaben (Standardlimit 10) mit Volltext-Freigabe für ausgehende Nachrichten, gebündeltes Aufwecken von Medien-Runden über Neustarts hinweg und neustartsicheres Warten auf Befehle mit Lese-Deduplizierung wurden verbessert.

### Behoben

- Seitenabbau, Fokusverwaltung und Ruhezustand verdeckter Ansichten im integrierten Browser gehärtet, sodass das Schließen von Seiten während Agentenläufen die App nicht mehr zum Absturz bringt.
- Kanonisierung von Arbeitsbereichen auf zugeordneten Windows-Netzlaufwerken, sichere Bereinigung symbolisch verknüpfter Speicherpfade, wiederholte Seitenbearbeitungen in OOXML/PDF sowie Prüfungen auf unaufgeräumte Zombie-Prozesse und PID-Wiederverwendung unter Linux/macOS behoben.

### Sicherheit

- Shell-Schutzmechanismen für `gh`-CLI und `git push --force`, Streaming-Schwärzung von Geheimnissen, Authentifizierung für Eigentümer und gekoppelte Telefone auf `PAGE_HOST`-Loopback-Proxys sowie Flag-Isolation für `easyhub://`-Deep-Links gehärtet.
- `zbus` (`5.19.3`), `secret-service` (`5.2.0`), `js-yaml` (`4.4.1`), `nodemailer` (`10.6.11`), `ws` (`8.23.4`), `vite` (`7.3.8`) und `electron` (`43.10.1`) aktualisiert, um Sicherheitshinweise zu beheben.

## v0.2.0 - 2026-12-20

### Hinzugefügt

- Benutzerdefinierte Bildanbieter unterstützen nun Bilderzeugung und -bearbeitung; öffentliche unverschlüsselte HTTP-Endpunkte werden standardmäßig blockiert.
- Sandbox-gestützte JavaScript-Tool-Orchestrierung (`codemode`) hinzugefügt, um mehrstufige Tool-Aufrufe in einem isolierten Worker auszuführen.
- Transkriptsuche in der Ansicht (`Ctrl+F`) in der Terminal-Oberfläche sowie Unicode-Diagrammdarstellung, Inline-Terminalbilder, anklickbare Hyperlinks und Sitzungsfortsetzung im Terminal hinzugefügt.
- Bereichsbezogene Prüfpunkte zum Pausieren und Fortsetzen von Sitzungen, optionale Zusammenfassungen beim Zurückspulen verworfener Zweige und optionale Fortschrittshinweise bei langen stillen Läufen hinzugefügt.
- Schwebendes Benachrichtigungsfeld mit Signalton für unsigniertes macOS sowie arm64-Updater-Unterstützung mit SHA-512-Prüfung hinzugefügt.
- Das EasyHub-Branding in der Desktop-App, auf Webseiten und bei Symbolen wurde auf das neue EH-Bandlogo aktualisiert.

### Verbessert

- Vorschläge für die nächste Nachricht brechen jetzt sofort beim Tippen ab, setzen Zeitlimits durch und laufen mit geringerem Aufwand.
- Runden-Snapshots decken nun auch normale Verzeichnisse und konflikterkennende Wiederherstellung ab; Terminalausgaben bleiben nach dem Beenden von Hintergrundprozessen erhalten.
- Prompt-Caching während Tool- und Freigabepausen, Stichwortsuche für verzögerte Tools und automatische Wiederaufnahme unterbrochener MCP-Streams wurden verbessert.
- Laden des Sitzungsverlaufs, Zurückspulen, Bereinigen, Speichern von Räumen, Nutzungsübersichten, Dateisortierung im Arbeitsbereich, Remote-Videocodierung sowie Bild- und PDF-Darstellung wurden beschleunigt.

### Behoben

- Bessere Erkennung von hängenden Antworten, stillen Abbrüchen ohne Ausgabe, Kontextlimit-Überschreitungen und verschachtelten Gateway-Fehlern über Anbieter hinweg.
- Browser-Profilimport mit Überwachung des Download-Ordners behoben, Installationsfehler des Effort-Judge-Modells in Status und Protokollen sichtbar gemacht und Regeln für Webhook-Namen direkt eingeblendet.
- Aufwandsbegrenzung und Abbruch-Wettläufe bei Hintergrund-Nebenfragen sowie die Terminaleingabe bei verzögerten Antworten behoben.
- Signierung des Windows-Installationsprogramms wiederhergestellt und Git-Worktree-Statusprüfungen unter nicht-englischen Gebietsschemata korrigiert.

### Sicherheit

- Projekt-Vertrauensprüfungen auf Prompt-Hooks und Projekt-Anweisungsdateien vor dem Ausführen oder Laden ausgeweitet.
- MCP-OAuth-Verbindungen durch Ausstellerprüfung abgesichert sowie Sandbox-Isolation, SSH-Client-Standards und Authentifizierung von Hintergrund-Terminalsitzungen verschärft.

## v0.1.0 - 2026-12-04

- Chrome-Passwörter werden in einem geführten Ablauf importiert: EasyHub liest direkt, was es lesen kann (Windows, macOS), öffnet dann die Export-Seite von Chrome, findet die exportierte CSV im Download-Ordner, importiert und löscht sie. Exporte von Firefox, Bitwarden, 1Password und LastPass werden ebenfalls erkannt. Abweichende Passwörter warten auf Ihre Entscheidung, und der Import lässt sich rückgängig machen. Der Cookie-Import entfällt.

Erste EasyHub-Version. Herkunft und Lizenzangaben stehen in `NOTICE.md`.
