# Registro delle modifiche

Modifiche rilevanti, dalla più recente. La pipeline di deploy rifiuta di rilasciare finché la sezione Unreleased è vuota, e la contrassegna con la versione rilasciata.

## Unreleased

## v0.1.0 - 2026-12-04

- Le password di Chrome si importano in un unico percorso guidato: EasyHub legge direttamente ciò che può (Windows, macOS), apre la pagina di esportazione di Chrome, trova il CSV esportato in Download, lo importa e lo elimina. Sono riconosciute anche le esportazioni di Firefox, Bitwarden, 1Password e LastPass. Le password diverse da quelle salvate attendono la tua scelta e l’importazione può essere annullata. L’importazione dei cookie è stata rimossa.

Prima versione di EasyHub, derivata da mixdog. Origine e attribuzioni di licenza sono in `NOTICE.md`.
