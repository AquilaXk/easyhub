# Journal des modifications

Changements notables, du plus récent au plus ancien. Le pipeline Deploy refuse de publier tant que
la section Unreleased est vide, et l'estampille avec la version publiée.

## Unreleased

## v0.1.0 - 2026-12-04

- Les mots de passe Chrome s’importent en un seul parcours guidé : EasyHub lit directement ce qu’il peut (Windows, macOS), ouvre la page d’export de Chrome, trouve le CSV exporté dans Téléchargements, l’importe puis le supprime. Les exports de Firefox, Bitwarden, 1Password et LastPass sont aussi reconnus. Les mots de passe qui diffèrent de ceux enregistrés attendent votre choix, et l’import peut être annulé. L’import des cookies est supprimé.

Première version d'EasyHub, dérivée de mixdog. L'origine et les mentions de licence figurent dans `NOTICE.md`.
