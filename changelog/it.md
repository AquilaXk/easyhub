# Registro delle modifiche

Modifiche rilevanti, dalla più recente. La pipeline di deploy rifiuta di rilasciare finché la sezione Unreleased è vuota, e la contrassegna con la versione rilasciata.

## Unreleased

### Aggiunto

- I provider di immagini personalizzati ora supportano sia la generazione sia la modifica di immagini, con gli endpoint HTTP pubblici in chiaro bloccati per impostazione predefinita.
- Aggiunta l’orchestrazione di strumenti JavaScript in sandbox (`codemode`) per eseguire chiamate di strumenti in più passaggi all’interno di un worker isolato.
- Aggiunta la ricerca nella trascrizione visibile (`Ctrl+F`) nell’interfaccia terminale, insieme al rendering di diagrammi Unicode, immagini inline nel terminale, collegamenti cliccabili e ripresa delle sessioni del terminale.
- Aggiunti checkpoint con ambito per mettere in pausa e riprendere le sessioni, riepiloghi opzionali al riavvolgimento di rami abbandonati e promemoria opzionali di avanzamento durante lunghe esecuzioni silenziose.
- Aggiunto un pannello di notifica flottante con segnale acustico per macOS non firmato e supporto all’aggiornamento arm64 con verifica SHA-512.
- Aggiornato il branding di EasyHub su app desktop, pagine web e icone al nuovo logo a nastro EH.

### Migliorato

- I suggerimenti per il messaggio successivo ora si annullano appena inizi a scrivere, applicano timeout ed eseguono con sforzo ridotto.
- Estesi gli snapshot di turno alle directory normali e al ripristino consapevole dei conflitti, mantenendo l’output del terminale disponibile dopo la chiusura dei processi in background.
- Migliorati il caching dei prompt durante le pause di strumenti e approvazioni, la ricerca per parole chiave degli strumenti differiti e la ripresa automatica dei flussi MCP interrotti.
- Velocizzati il caricamento della cronologia di sessione, il riavvolgimento, la pulizia, il salvataggio delle stanze, i riepiloghi d’uso, l’ordinamento dei file nell’area di lavoro, la codifica video remota e il rendering di immagini e PDF.

### Risolto

- Migliorato il rilevamento di risposte bloccate, arresti silenziosi senza output, superamenti del limite di contesto ed errori gateway annidati tra i provider.
- Corretta l’importazione dei profili del browser con monitoraggio della cartella Download, resi visibili in stato e log gli errori di installazione del modello effort judge e mostrate inline le regole di denominazione dei webhook.
- Risolti i limiti di sforzo e le race condition di annullamento per le domande secondarie in background, oltre alla gestione dell’input del terminale per risposte ritardate.
- Ripristinata la firma del programma di installazione di Windows e corretti i controlli di stato dei worktree Git su impostazioni locali non inglesi.

### Sicurezza

- Estesi i controlli di fiducia del progetto agli hook di prompt e ai file di istruzioni del progetto prima di eseguirli o caricarli.
- Rafforzate le connessioni MCP OAuth con verifica dell’emittente e irrigiditi l’isolamento della sandbox, le impostazioni predefinite del client SSH e l’autenticazione delle sessioni terminale in background.

## v0.1.0 - 2026-12-04

- Le password di Chrome si importano in un unico percorso guidato: EasyHub legge direttamente ciò che può (Windows, macOS), apre la pagina di esportazione di Chrome, trova il CSV esportato in Download, lo importa e lo elimina. Sono riconosciute anche le esportazioni di Firefox, Bitwarden, 1Password e LastPass. Le password diverse da quelle salvate attendono la tua scelta e l’importazione può essere annullata. L’importazione dei cookie è stata rimossa.

Prima versione di EasyHub. Origine e attribuzioni di licenza sono in `NOTICE.md`.
