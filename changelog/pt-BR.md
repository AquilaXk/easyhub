# Registro de alterações

Principais mudanças, das mais recentes para as mais antigas. O pipeline de Deploy se recusa a publicar uma versão enquanto a seção Unreleased estiver vazia e a carimba com a versão publicada.

## Unreleased

## v0.1.0 - 2026-12-04

- As senhas do Chrome são importadas em um único fluxo guiado: o EasyHub lê diretamente o que consegue (Windows, macOS), abre a página de exportação do Chrome, encontra o CSV exportado em Downloads, importa e exclui o arquivo. Exportações do Firefox, Bitwarden, 1Password e LastPass também são reconhecidas. Senhas diferentes das salvas aguardam sua escolha, e a importação pode ser desfeita. A importação de cookies foi removida.

Primeira versão do EasyHub, derivada do mixdog. A origem e as atribuições de licença estão em `NOTICE.md`.
