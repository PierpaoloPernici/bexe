# Handover fase 1 — Stato di Bexe in Rex

**Stato del lavoro** — Proposta da implementare. Questo documento non modifica il comportamento di Bexe.

## Obiettivo e perimetro

Rendere riconoscibili le sessioni Basalt anche da una scheda in secondo piano. Usare il titolo OSC 2 per modello e fase, e il [Program Status Protocol di Rex](https://www.superlogical.com/rex/docs/build/program-status) per stato, messaggio e percentuale di caricamento. Rex decide come presentarli. Verificare i dati emessi separatamente dalla resa grafica.

Mantenere un solo record radice senza `id`, con `app=log`. Rimandare alla fase 2 record per modello, gerarchie e script Lua. Nessuna nuova opzione CLI, dipendenza, gestione di finestre o interrogazione del terminale. Conservare il supporto Orca.

Prima di intervenire seguire `AGENTS.md`. Leggere anche `../AGENTS.md`, `../CONTRIBUTING.md`, documentazione, implementazione e test di Basalt e, se presente, `../run.sh`. Verificare in particolare i dati disponibili durante l'avvio. Non modificare Basalt, configurazioni o launcher originale.

## Punto di partenza

| File | Cosa verificare o modificare |
| --- | --- |
| `src/integration/terminal.rs` | `TerminalReporter` deduplica il titolo e distingue attività con un booleano. Due fasi consecutive entrambe occupate oggi non aggiornano il messaggio. Estendere il confronto all'intero report. |
| `src/telemetry.rs` | `Snapshot::busy()` distingue lavoro, inattività e dati insufficienti. Preservare questa distinzione. |
| `src/tui/home.rs` | Riutilizzare le regole di Home per fase, modello e percentuale, estraendo la logica condivisa se serve. Evitare dipendenze del launcher dai widget. |
| `src/tui/session.rs`, `src/launcher.rs` | Sostituire il passaggio del solo booleano nei percorsi TUI e plain. Mantenere i writer iniettabili per i test. |
| `src/tui.rs` | Collegare `run_with_display`, rientro dall'editor e completamento delle validazioni al reporter esistente. |
| `src/main.rs` | Verificare entrambe le modalità di `bexe run` e la sessione avviata dal picker. Lasciare invariato `bexe list`. |

**Rischio principale** — Entrambi i percorsi avviano oggi `Monitor` dopo il segnale di disponibilità nei log. Verificare con una sequenza di avvio simulata se il caricamento iniziale precede quel segnale. In tal caso riutilizzare i log di avanzamento di Basalt anche prima del monitor. Nel percorso plain mantenere il drenaggio continuo di entrambi gli stream e inviare gli OSC dal supervisore. Non anticipare richieste autenticate verso una porta che potrebbe appartenere a un altro processo. Senza una fonte attendibile mantenere l'avanzamento indeterminato.

## Comportamento atteso

Usare messaggi brevi in inglese come nel resto dell'app. Gli esempi sono in chiaro prima della codifica. Omettere i dati sconosciuti.

| Evento | Stato OSC 7501 | Esempio di messaggio |
| --- | --- | --- |
| Apertura o ritorno al picker | `idle` | Choose a configuration |
| Validazione dopo modifica | `working` | Validating configuration |
| Verdetto valido, invalido o indisponibile | `idle` | Configuration valid / Configuration invalid / Validation unavailable |
| Avvio | `working` | Starting Basalt |
| Caricamento confermato | `working`, con `progress=42` se disponibile | Loading Qwen4-35B · 42% |
| Prefill o generazione | `working` | Processing prompt / Generating · 125 tok/s |
| Più richieste o coda | `working` | 2 active · 3 queued |
| Scaricamento in corso | `working` | Unloading model |
| Nessuna attività confermata | `idle` | Qwen4-35B ready / Model sleeping / Waiting for requests |
| Uscita 0 | `done` | The server stopped |
| Interruzione 130 o 143 | `idle` | Stopped (Ctrl+C) / Stopped (SIGTERM) |
| Avvio fallito o altra uscita non zero | `error` | Failed to start server / Server exited with code 1 |

- Comporre titoli come `basalt · Qwen4-35B · Loading 42%`, `basalt · Qwen4-35B · 125 tok/s` o `bexe · Choose a configuration`. Usare un titolo generico se il modello attivo è ambiguo. Non usare il modello selezionato nella scheda Models come prova di attività.
- Dare precedenza all'uscita, poi a caricamento o scaricamento confermati, coda o concorrenza, generazione o prefill, infine inattività confermata. Il listener disponibile da solo non certifica che il modello sia pronto. Conservare l'informazione sulla porta di ascolto nei messaggi di avvio dove già presente.
- Durante il caricamento usare nell'ordine la percentuale pertinente di `/health`, `live.load.percent` di `/metrics`, poi un log Basalt riferito al caricamento corrente. Accettare solo valori finiti tra 0 e 100 inclusi. Troncare all'intero per non anticipare il 100%. Nessuna interpolazione. Rimuovere `progress` quando cambia fase o manca una percentuale valida nel nuovo campione di caricamento.
- Usare solo velocità live coerenti con la dashboard. Mai mostrare la velocità della richiesta precedente o inventare contatori mancanti. Se l'attività è ignota, conservare lo stato precedente. Timeout, 401 e 503 da soli non implicano arresto, inattività o richiesta di credenziali.
- Pubblicare il verdetto solo per la selezione e revisione correnti. Ignorare risultati obsoleti o ricevuti durante una sessione. Ripristinare il titolo dopo l'editor anche se la cache lo considera invariato. Su annullamento del picker lasciare `idle`. Non usare `blocked` senza una domanda che richieda davvero una risposta.
- Mantenere il risultato finale finché l'utente non torna al picker. Ignorare campioni tardivi. Azzerare la cache a ogni nuova sessione.

## Emissione e compatibilità

1. Calcolare titolo e report con una funzione pura condivisa. Tenere scrittura e deduplicazione in `TerminalReporter`. Nessun I/O nel rendering, nessun polling aggiuntivo.
2. Conservare i controlli su stdout TTY, `TERM_PROGRAM` Rex/Orca senza distinzione di maiuscole e `terminal != "never"`. Anche `always` deve rispettare TTY e host supportato.
3. Ogni report sostituisce il precedente. Emettere sempre `state`, `app=log` e `msg` in Base64 standard UTF-8. Esempio per il messaggio “Loading” con terminatore ST in notazione Rust.

   ```rust
   "\x1b]7501;state=working:app=log:progress=42:msg=TG9hZGluZw==\x1b\\"
   ```

4. Rimuovere i controlli C0, DEL e C1 anche dal titolo OSC 2, prima di formattare le sequenze. Troncare ai confini UTF-8. Per `msg` rispettare 2048 byte decodificati e 2732 codificati, massimo 4096 byte per sequenza OSC 7501. Il limite di 192 byte decodificati riguarda il campo `title` di OSC 7501, qui superfluo. Tenere breve il titolo OSC 2. Escludere segreti, prompt, percorsi privati ed errori grezzi.
5. Confrontare separatamente titolo e report effettivi. Nessun heartbeat. Limitare le variazioni della sola velocità a una al secondo con orologio monotono testabile. Inviare subito cambi di fase, modello, avanzamento intero e uscita.

## Verifica e consegna

- [ ] Test su buffer per Rex e Orca con sequenze complete, Base64, Unicode lungo, controlli inclusi ESC e BEL, limiti, duplicati e assenza di output su pipe, host ignoto e modalità disattivata.
- [ ] Simulare avvio prima del segnale ready, caricamento 0 → 42 → 100, percentuale assente o invalida, nuovo caricamento e passaggio a generazione senza transizione intermedia a idle. Verificare che sparisca `progress`.
- [ ] Simulare prefill, velocità variabile, coda, inattività, sospensione, dati parziali, perdita e ripresa della telemetria. Verificare il limite di frequenza senza attese reali.
- [ ] Provare picker, editor, validazioni concorrenti, cambio selezione, annullamento, avvio e ritorno al picker. Coprire uscita 0, 130, 143, altro errore, spawn fallito e campioni tardivi nei percorsi applicabili.
- [ ] Eseguire `cargo fmt --check`, `cargo clippy` e `cargo test`. Verificare con Basalt e Rex e, se disponibile, Orca in una scheda in secondo piano. Distinguere verifiche simulate, dal vivo e non eseguite.
- [ ] Aggiornare la sezione terminale di `README.md`, la roadmap di `AGENTS.md` e `CHANGELOG.md` sotto `## Unreleased` insieme all'implementazione. Nessun rilascio previsto da questo handover.
