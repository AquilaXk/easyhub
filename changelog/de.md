# Änderungsprotokoll

Wichtige Änderungen, die neuesten zuerst. Die Deploy-Pipeline verweigert einen Release, solange der Abschnitt „Unreleased“ leer ist, und versieht ihn mit der veröffentlichten Version.

## Unreleased

- Chrome-Passwörter werden in einem geführten Ablauf importiert: EasyHub liest direkt, was es lesen kann (Windows, macOS), öffnet dann die Export-Seite von Chrome, findet die exportierte CSV im Download-Ordner, importiert und löscht sie. Exporte von Firefox, Bitwarden, 1Password und LastPass werden ebenfalls erkannt. Abweichende Passwörter warten auf Ihre Entscheidung, und der Import lässt sich rückgängig machen. Der Cookie-Import entfällt.

## v0.1.0 - 2026-12-04

Erste EasyHub-Version, abgeleitet von mixdog. Herkunft und Lizenzangaben stehen in `NOTICE.md`.
