# Registro delle modifiche

Modifiche rilevanti, dalla più recente. La pipeline di deploy rifiuta di rilasciare finché la sezione Unreleased è vuota, e la contrassegna con la versione rilasciata.

## Unreleased

## v0.3.0 - 2027-01-02

### Aggiunto

- Aggiunta la compattazione in background su più tratti con riepiloghi progressivi, regole attive citate, fork di sessioni in corso, fork a livello di messaggio, riapplicazione dopo annullamento e riparazione delle sessioni danneggiate.
- Aggiunti lettura in puro Rust e rendering PDF di file Hangul (`.hwpx`/`.hwp`), rilevamento dell’attività vocale con Silero VAD, pianificazioni cron personalizzate e controlli di ispezione e pulizia di disco e archiviazione.
- Aggiunti 16 temi cromatici MIT predefiniti, opzioni per la larghezza della conversazione (`default`, `wide`, `full`), controlli per lo stile di risposta, matematica inline con singolo dollaro e cache LRU KaTeX limitata, onboarding in 5 passaggi con correzioni Doctor in un clic e guida utente in inglese e coreano.
- Aggiunti l’archiviazione su file multi-account per Antigravity `agy acp` con fallback consapevole delle quote, il supporto ai modelli StepFun e DeepSeek, il livello di sforzo `persistent` di GPT-6.3 e il proxy loopback opzionale `PAGE_HOST` con streaming multimediale a blocchi Range `206` per telefoni associati.

### Migliorato

- Velocizzati la virtualizzazione della trascrizione, il rendering incrementale, la riproduzione del terminale zero-copy e il matching regex con cicli lazy O(1) per documenti di grandi dimensioni, e ridotte di 3 volte le cache condivise del grafo del codice con paginazione keyset.
- Spostata in background la pulizia dei worktree con archiviazione e ripristino del lavoro non committato, aggiunta la protezione per i file gitignored univoci e scollegati i processi avviati dall’utente affinché sopravvivano ai riavvii dell’app.
- Migliorati i passaggi bidirezionali tra bot (limite predefinito 10) con approvazione del testo completo in uscita, i risvegli raggruppati dei turni multimediali tra i riavvii e l’attesa dei comandi resistente ai riavvii con deduplicazione delle letture.

### Risolto

- Rafforzati la chiusura delle pagine, la gestione del focus e la messa a riposo delle viste nascoste nel browser integrato, così che la chiusura di pagine durante le esecuzioni degli agenti non provochi più arresti anomali dell’app.
- Risolti la canonicalizzazione degli spazi di lavoro su unità di rete mappate in Windows, la sicurezza nella pulizia dell’archiviazione con collegamenti simbolici, le modifiche ripetute di pagine OOXML/PDF e i controlli su processi zombie non raccolti e riutilizzo di PID su Linux e macOS.

### Sicurezza

- Rafforzati le protezioni shell per la CLI `gh` e `git push --force`, l’oscuramento dei segreti in streaming, l’autenticazione del proprietario e dei telefoni associati sui proxy loopback `PAGE_HOST` e l’isolamento dei flag nei deep-link `easyhub://`.
- Aggiornati `zbus` (`5.19.3`), `secret-service` (`5.2.0`), `js-yaml` (`4.4.1`), `nodemailer` (`10.6.11`), `ws` (`8.23.4`), `vite` (`7.3.8`) ed `electron` (`43.10.1`) per risolvere avvisi di sicurezza.

## v0.2.0 - 2026-12-20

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
