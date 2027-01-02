# Registro de alterações

Principais mudanças, das mais recentes para as mais antigas. O pipeline de Deploy se recusa a publicar uma versão enquanto a seção Unreleased estiver vazia e a carimba com a versão publicada.

## Unreleased

## v0.3.0 - 2027-01-02

### Adicionado

- Adicionada compactação em segundo plano em múltiplos trechos com resumos contínuos, regras ativas citadas, fork de sessão em andamento, fork por mensagem, reaplicação após desfazer e reparo de sessões danificadas.
- Adicionados leitura em Rust puro e renderização para PDF de arquivos Hangul (`.hwpx`/`.hwp`), detecção de atividade de voz com Silero VAD, agendamentos cron personalizados e controles de inspeção e limpeza de disco e armazenamento.
- Adicionados 16 temas de cores MIT predefinidos, opções de largura da conversa (`default`, `wide`, `full`), controles de estilo de resposta, matemática em linha com cifrão simples e cache LRU limitado do KaTeX, integração inicial em 5 etapas com correções do Doctor em um clique e guia do usuário em inglês e coreano.
- Adicionados armazenamento em arquivo para múltiplas contas do Antigravity `agy acp` com fallback ciente de cota, suporte aos modelos StepFun e DeepSeek, nível de esforço `persistent` do GPT-6.3 e proxy de loopback opcional `PAGE_HOST` com streaming de mídia fragmentado por faixa `206` para celulares pareados.

### Melhorado

- Acelerados a virtualização da transcrição, a renderização incremental, a reprodução de terminal zero-copy e a correspondência regex com laços preguiçosos O(1) para documentos grandes, reduzindo em 3 vezes os caches compartilhados de grafo de código com paginação keyset.
- Movida a limpeza de worktrees para segundo plano com arquivamento e restauração de trabalho não confirmado, adicionada proteção a arquivos gitignored exclusivos e desacoplados processos iniciados pelo usuário para que sobrevivam a reinicializações do aplicativo.
- Melhorados os repasses bidirecionais entre bots (limite padrão 10) com aprovação do texto completo de saída, despertares agrupados de turnos de mídia entre reinicializações e espera de comandos resiliente a reinicializações com deduplicação de leituras.

### Corrigido

- Reforçados o encerramento de páginas, o controle de foco e o repouso de visualizações ocultas no navegador integrado para que fechar páginas durante execuções de agentes não trave mais o aplicativo.
- Corrigidos a canonicalização de workspaces em unidades de rede mapeadas no Windows, a segurança na limpeza de armazenamento com links simbólicos, edições repetidas de páginas em OOXML/PDF e verificações de processos zumbis não coletados e reutilização de PID no Linux e macOS.

### Segurança

- Reforçadas as proteções de shell para a CLI `gh` e `git push --force`, ocultação de segredos em streaming, autenticação de proprietário e celular pareado em proxies de loopback `PAGE_HOST` e isolamento de flags em deep links `easyhub://`.
- Atualizados `zbus` (`5.19.3`), `secret-service` (`5.2.0`), `js-yaml` (`4.4.1`), `nodemailer` (`10.6.11`), `ws` (`8.23.4`), `vite` (`7.3.8`) e `electron` (`43.10.1`) para tratar avisos de segurança.

## v0.2.0 - 2026-12-20

### Adicionado

- Provedores de imagem personalizados agora oferecem suporte à geração e edição de imagens, com endpoints HTTP públicos em texto puro bloqueados por padrão.
- Adicionada orquestração de ferramentas JavaScript em sandbox (`codemode`) para executar chamadas de ferramentas em várias etapas dentro de um worker isolado.
- Adicionada busca na transcrição visível (`Ctrl+F`) na interface de terminal, junto com renderização de diagramas Unicode, imagens em linha no terminal, hiperlinks clicáveis e retomada de sessão no terminal.
- Adicionados pontos de verificação com escopo para pausar e retomar sessões, resumos opcionais ao retroceder ramificações abandonadas e avisos opcionais de progresso em execuções longas e silenciosas.
- Adicionado painel flutuante de notificações com aviso sonoro para macOS sem assinatura e suporte ao atualizador arm64 com verificação SHA-512.
- Atualizada a identidade visual do EasyHub no aplicativo desktop, nas páginas web e nos ícones para o novo logotipo de fita EH.

### Melhorado

- As sugestões da próxima mensagem agora são canceladas assim que você começa a digitar, aplicam tempos limite e rodam com menos esforço.
- Instantâneos de turno expandidos para diretórios comuns e restauração ciente de conflitos, mantendo a saída do terminal disponível após o encerramento de processos em segundo plano.
- Melhorados o cache de prompts durante pausas de ferramentas e aprovações, a busca por palavras-chave de ferramentas adiadas e a retomada automática de fluxos MCP interrompidos.
- Acelerados o carregamento do histórico de sessões, retrocesso, limpeza, salvamento de salas, resumos de uso, ordenação de arquivos do workspace, codificação de vídeo remoto e renderização de imagens e PDF.

### Corrigido

- Melhorada a detecção de respostas travadas, paradas silenciosas sem saída, estouros de limite de contexto e erros aninhados de gateway entre provedores.
- Corrigida a importação de perfis do navegador com monitoramento da pasta Downloads, exibidas falhas de instalação do modelo effort judge no status e nos logs e mostradas em linha as regras de nome de webhook.
- Corrigidos os limites de esforço e condições de corrida no cancelamento de perguntas paralelas em segundo plano, bem como o tratamento de entrada no terminal para respostas atrasadas.
- Restaurada a assinatura do instalador do Windows e corrigidas as verificações de status de worktrees Git em idiomas diferentes do inglês.

### Segurança

- Estendidas as verificações de confiança do projeto para hooks de prompt e arquivos de instruções do projeto antes de executá-los ou carregá-los.
- Reforçadas as conexões MCP OAuth com verificação de emissor e endurecidos o isolamento da sandbox, os padrões do cliente SSH e a autenticação de sessões de terminal em segundo plano.

## v0.1.0 - 2026-12-04

- As senhas do Chrome são importadas em um único fluxo guiado: o EasyHub lê diretamente o que consegue (Windows, macOS), abre a página de exportação do Chrome, encontra o CSV exportado em Downloads, importa e exclui o arquivo. Exportações do Firefox, Bitwarden, 1Password e LastPass também são reconhecidas. Senhas diferentes das salvas aguardam sua escolha, e a importação pode ser desfeita. A importação de cookies foi removida.

Primeira versão do EasyHub. A origem e as atribuições de licença estão em `NOTICE.md`.
