# Journal des modifications

Changements notables, du plus récent au plus ancien. Le pipeline Deploy refuse de publier tant que
la section Unreleased est vide, et l'estampille avec la version publiée.

## Unreleased

## v0.3.0 - 2027-01-02

### Ajouté

- Ajout de la compaction en arrière-plan sur plusieurs tranches avec résumés continus, règles actives citées, bifurcation de session en cours, bifurcation au niveau d’un message, réapplication après annulation et réparation de sessions endommagées.
- Ajout de la lecture Hangul (`.hwpx`/`.hwp`) en Rust pur avec rendu PDF, de la détection d’activité vocale Silero VAD, des planifications cron personnalisées ainsi que des contrôles d’inspection et de nettoyage du disque et du stockage.
- Ajout de 16 thèmes de couleurs MIT prédéfinis, d’options de largeur de conversation (`default`, `wide`, `full`), de réglages du style de réponse, des formules mathématiques en ligne avec un seul dollar et cache LRU KaTeX borné, d’une prise en main en 5 étapes avec correctifs Doctor en un clic et d’un guide utilisateur en anglais et en coréen.
- Ajout du stockage sur fichier multi-comptes pour Antigravity `agy acp` avec bascule selon le quota, de la prise en charge des modèles StepFun et DeepSeek, du niveau d’effort `persistent` de GPT-6.3 et d’un proxy loopback `PAGE_HOST` optionnel avec diffusion multimédia fragmentée par plages `206` pour les téléphones appairés.

### Amélioré

- Accélération de la virtualisation de la transcription, du rendu incrémental, de la relecture de terminal sans copie et de la correspondance regex à boucle paresseuse en O(1) sur les grands documents, et réduction par 3 des caches partagés de graphe de code avec pagination par clé.
- Déplacement du nettoyage des worktrees en arrière-plan avec archivage et restauration du travail non validé, protection des fichiers gitignored uniques et détachement des processus lancés par l’utilisateur afin qu’ils survivent aux redémarrages de l’application.
- Amélioration des transferts bidirectionnels entre bots (limite par défaut à 10) avec approbation complète du texte sortant, des réveils groupés de tours multimédias après redémarrage et de l’attente de commandes résistante aux redémarrages avec déduplication des lectures.

### Corrigé

- Durcissement de la fermeture des pages, de la gestion du focus et de la mise au repos des vues masquées du navigateur intégré afin que la fermeture de pages pendant l’exécution d’un agent ne fasse plus planter l’application.
- Correction de la canonisation des espaces de travail sur les lecteurs réseau mappés de Windows, de la sécurité du nettoyage de stockage avec liens symboliques, des modifications répétées de pages OOXML/PDF ainsi que des vérifications de processus zombies non récoltés et de réutilisation de PID sous Linux et macOS.

### Sécurité

- Renforcement des protections shell pour la CLI `gh` et `git push --force`, du masquage des secrets en flux, de l’authentification du propriétaire et des téléphones appairés sur les proxys loopback `PAGE_HOST`, ainsi que de l’isolation des options dans les liens profonds `easyhub://`.
- Mise à jour de `zbus` (`5.19.3`), `secret-service` (`5.2.0`), `js-yaml` (`4.4.1`), `nodemailer` (`10.6.11`), `ws` (`8.23.4`), `vite` (`7.3.8`) et `electron` (`43.10.1`) pour traiter des avis de sécurité.

## v0.2.0 - 2026-12-20

### Ajouté

- Les fournisseurs d’images personnalisés prennent désormais en charge la génération et l’édition d’images, avec blocage par défaut des points de terminaison HTTP publics non chiffrés.
- Ajout de l’orchestration d’outils JavaScript en bac à sable (`codemode`) pour exécuter des appels d’outils en plusieurs étapes dans un worker isolé.
- Ajout de la recherche dans la transcription affichée (`Ctrl+F`) dans l’interface terminal, ainsi que du rendu de diagrammes Unicode, des images intégrées au terminal, des liens cliquables et de la reprise de session terminal.
- Ajout de points de contrôle de pause et reprise de session à portée définie, de résumés optionnels lors du retour en arrière sur des branches abandonnées et de rappels de progression optionnels lors de longues exécutions silencieuses.
- Ajout d’un panneau de notification flottant avec sonnerie audio pour macOS non signé et prise en charge du programme de mise à jour arm64 avec vérification SHA-512.
- Mise à jour de l’identité visuelle d’EasyHub dans l’application de bureau, les pages web et les icônes avec le nouveau logo ruban EH.

### Amélioré

- Les suggestions du message suivant s’annulent désormais dès que vous commencez à taper, appliquent des délais d’expiration et s’exécutent avec un effort réduit.
- Extension des instantanés de tour aux répertoires ordinaires et à la restauration consciente des conflits, avec conservation de la sortie du terminal après la fin des processus en arrière-plan.
- Amélioration de la mise en cache des prompts pendant les pauses d’outils et d’approbation, de la recherche par mots-clés des outils différés et de la reprise automatique des flux MCP interrompus.
- Accélération du chargement de l’historique de session, du retour en arrière, du nettoyage, de l’enregistrement des salles, des résumés d’utilisation, du tri des fichiers de l’espace de travail, de l’encodage vidéo à distance et du rendu d’images et de PDF.

### Corrigé

- Meilleure détection des réponses bloquées, des arrêts silencieux sans sortie, des dépassements de limite de contexte et des erreurs de passerelle imbriquées selon les fournisseurs.
- Correction de l’importation de profil de navigateur avec surveillance du dossier Téléchargements, affichage des échecs d’installation du modèle effort judge dans l’état et les journaux, et affichage en ligne des règles de nommage des webhooks.
- Correction des limites d’effort et des conflits d’annulation pour les questions secondaires en arrière-plan, ainsi que de la gestion des entrées terminal pour les réponses différées.
- Restauration de la signature de l’installateur Windows et correction des vérifications d’état des worktrees Git dans les paramètres régionaux non anglophones.

### Sécurité

- Extension des vérifications de confiance de projet aux hooks de prompt et aux fichiers d’instructions du projet avant leur exécution ou chargement.
- Renforcement des connexions MCP OAuth avec vérification de l’émetteur, ainsi que de l’isolation du bac à sable, des paramètres SSH par défaut et de l’authentification des sessions terminal en arrière-plan.

## v0.1.0 - 2026-12-04

- Les mots de passe Chrome s’importent en un seul parcours guidé : EasyHub lit directement ce qu’il peut (Windows, macOS), ouvre la page d’export de Chrome, trouve le CSV exporté dans Téléchargements, l’importe puis le supprime. Les exports de Firefox, Bitwarden, 1Password et LastPass sont aussi reconnus. Les mots de passe qui diffèrent de ceux enregistrés attendent votre choix, et l’import peut être annulé. L’import des cookies est supprimé.

Première version d'EasyHub. L'origine et les mentions de licence figurent dans `NOTICE.md`.
