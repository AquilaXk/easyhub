# Registro de cambios

Cambios destacados, de más reciente a más antiguo. El pipeline de Deploy se niega a publicar mientras
la sección Unreleased esté vacía, y la marca con la versión publicada.

## Unreleased

## v0.1.0 - 2026-12-04

- Las contraseñas de Chrome se importan en un solo flujo guiado: EasyHub lee directamente lo que puede (Windows, macOS), abre la página de exportación de Chrome, encuentra el CSV exportado en Descargas, lo importa y lo elimina. También reconoce exportaciones de Firefox, Bitwarden, 1Password y LastPass. Las contraseñas que difieren de las guardadas esperan tu decisión y la importación se puede deshacer. Se elimina la importación de cookies.

Primera versión de EasyHub, derivada de mixdog. El origen y la atribución de licencias constan en `NOTICE.md`.
