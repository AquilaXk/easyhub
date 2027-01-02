# Registro de cambios

Cambios destacados, de más reciente a más antiguo. El pipeline de Deploy se niega a publicar mientras
la sección Unreleased esté vacía, y la marca con la versión publicada.

## Unreleased

## v0.3.0 - 2027-01-02

### Añadido

- Se añadieron la compactación en segundo plano por tramos con resúmenes continuos, reglas activas citadas, bifurcación de sesiones en curso, bifurcación a nivel de mensaje, reaplicación tras deshacer y reparación de sesiones dañadas.
- Se añadieron lectura en Rust puro y renderizado a PDF de documentos Hangul (`.hwpx`/`.hwp`), detección de actividad de voz con Silero VAD, programaciones cron personalizadas y controles de inspección y limpieza de disco y almacenamiento.
- Se añadieron 16 temas de color MIT predefinidos, opciones de ancho de conversación (`default`, `wide`, `full`), controles de estilo de respuesta, matemáticas en línea con un solo signo de dólar y caché LRU acotada de KaTeX, incorporación en 5 pasos con correcciones de Doctor en un clic y una guía de usuario en inglés y coreano.
- Se añadieron almacenamiento en archivo de múltiples cuentas para Antigravity `agy acp` con respaldo según cuota, soporte para modelos StepFun y DeepSeek, nivel de esfuerzo `persistent` de GPT-6.3 y proxy loopback opcional `PAGE_HOST` con transmisión multimedia fragmentada por rangos `206` para teléfonos vinculados.

### Mejorado

- Se aceleraron la virtualización de la transcripción, el renderizado incremental, la reproducción de terminal sin copias y la coincidencia de expresiones regulares con bucles perezosos O(1) en documentos grandes, y se redujeron a un tercio las cachés compartidas del grafo de código con paginación por clave.
- Se trasladó la limpieza de worktrees a segundo plano con archivado y restauración del trabajo sin confirmar, se añadió protección para archivos gitignored únicos y se desacoplaron los procesos lanzados por el usuario para que sobrevivan a los reinicios de la aplicación.
- Se mejoraron los traspasos bidireccionales entre bots (límite predeterminado de 10) con aprobación del texto completo de salida, los despertares agrupados de turnos multimedia entre reinicios y la espera de comandos resistente a reinicios con deduplicación de lecturas.

### Corregido

- Se reforzaron el cierre de páginas, el manejo del foco y el reposo de vistas ocultas del navegador integrado para que cerrar páginas durante ejecuciones de agentes ya no provoque cierres inesperados de la aplicación.
- Se corrigieron la canonización de espacios de trabajo en unidades de red asignadas de Windows, la seguridad al limpiar almacenamiento con enlaces simbólicos, las ediciones repetidas de páginas en OOXML/PDF y las comprobaciones de procesos zombi no recolectados y reutilización de PID en Linux y macOS.

### Seguridad

- Se reforzaron las protecciones de shell para la CLI `gh` y `git push --force`, el ocultamiento de secretos en flujo, la autenticación del propietario y teléfonos vinculados en proxies loopback `PAGE_HOST` y el aislamiento de indicadores en enlaces profundos `easyhub://`.
- Se actualizaron `zbus` (`5.19.3`), `secret-service` (`5.2.0`), `js-yaml` (`4.4.1`), `nodemailer` (`10.6.11`), `ws` (`8.23.4`), `vite` (`7.3.8`) y `electron` (`43.10.1`) para abordar avisos de seguridad.

## v0.2.0 - 2026-12-20

### Añadido

- Los proveedores de imágenes personalizados ahora admiten generación y edición de imágenes, bloqueando de forma predeterminada los puntos finales HTTP públicos sin cifrar.
- Se añadió la orquestación de herramientas JavaScript en entorno aislado (`codemode`) para ejecutar llamadas de varios pasos dentro de un worker aislado.
- Se añadió búsqueda en la transcripción visible (`Ctrl+F`) en la interfaz de terminal, junto con diagramas Unicode, imágenes en línea en la terminal, hipervínculos clicables y reanudación de sesiones de terminal.
- Se añadieron puntos de control con alcance para pausar y reanudar sesiones, resúmenes opcionales al rebobinar ramas descartadas y avisos opcionales de progreso durante ejecuciones largas en silencio.
- Se añadió un panel flotante de notificaciones con sonido para macOS sin firma y soporte de actualizador arm64 con verificación SHA-512.
- Se actualizó la imagen de marca de EasyHub en la aplicación de escritorio, páginas web e iconos al nuevo logotipo de cinta EH.

### Mejorado

- Las sugerencias del siguiente mensaje ahora se cancelan en cuanto empiezas a escribir, aplican tiempos de espera y se ejecutan con menor esfuerzo.
- Las instantáneas de turno ahora cubren directorios normales y restauración consciente de conflictos, y la salida de terminal se conserva tras finalizar procesos en segundo plano.
- Se mejoraron el almacenamiento en caché de prompts durante pausas de herramientas y aprobaciones, la búsqueda por palabras clave de herramientas diferidas y la reanudación automática de flujos MCP interrumpidos.
- Se aceleraron la carga del historial de sesiones, el rebobinado, la limpieza, el guardado de salas, los resúmenes de uso, la ordenación de archivos del espacio de trabajo, la codificación de vídeo remoto y el renderizado de imágenes y PDF.

### Corregido

- Se mejoró la detección de respuestas bloqueadas, paradas silenciosas sin salida, excesos de límite de contexto y errores de pasarela anidados entre proveedores.
- Se corrigió la importación de perfiles del navegador con supervisión de la carpeta Descargas, se mostraron los fallos de instalación del modelo effort judge en el estado y los registros, y se mostraron en línea las reglas de nombres de webhooks.
- Se corrigieron los límites de esfuerzo y las condiciones de carrera al cancelar preguntas secundarias en segundo plano, así como el manejo de entrada de terminal ante respuestas retrasadas.
- Se restauró la firma del instalador de Windows y se corrigieron las comprobaciones de estado de worktrees de Git en configuraciones regionales no inglesas.

### Seguridad

- Se ampliaron las comprobaciones de confianza del proyecto a los hooks de prompt y a los archivos de instrucciones del proyecto antes de ejecutarlos o cargarlos.
- Se reforzaron las conexiones MCP OAuth con verificación de emisor y se endurecieron el aislamiento del sandbox, los valores predeterminados del cliente SSH y la autenticación de sesiones de terminal en segundo plano.

## v0.1.0 - 2026-12-04

- Las contraseñas de Chrome se importan en un solo flujo guiado: EasyHub lee directamente lo que puede (Windows, macOS), abre la página de exportación de Chrome, encuentra el CSV exportado en Descargas, lo importa y lo elimina. También reconoce exportaciones de Firefox, Bitwarden, 1Password y LastPass. Las contraseñas que difieren de las guardadas esperan tu decisión y la importación se puede deshacer. Se elimina la importación de cookies.

Primera versión de EasyHub. El origen y la atribución de licencias constan en `NOTICE.md`.
