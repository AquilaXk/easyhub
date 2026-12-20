# Änderungsprotokoll

Wichtige Änderungen, die neuesten zuerst. Die Deploy-Pipeline verweigert einen Release, solange der Abschnitt „Unreleased“ leer ist, und versieht ihn mit der veröffentlichten Version.

## Unreleased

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
