# iPaste

> Un gestor de portapapeles de escritorio local-first y cómodo para teclado que convierte copias temporales en piezas de flujo de trabajo buscables, organizadas y reutilizables.

**Idiomas:** [English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | Español | [Français](README.fr.md) | [Deutsch](README.de.md)



iPaste vive en la bandeja del sistema y registra el historial del portapapeles de forma local. Abre el panel con un atajo global, busca contenido anterior, pulsa Enter para pegar o guarda fragmentos usados con frecuencia en categorías para reutilizarlos a largo plazo.

Está pensado para personas que se mueven todo el día entre chats, navegadores, terminales, herramientas de diseño, notas y editores de código. Enlaces, comandos, valores de color, prompts, plantillas de respuesta y texto de capturas de pantalla no tienen por qué perderse en archivos temporales o hilos de chat antiguos.

![iPaste desktop preview](docs/assets/ipaste-app-preview.jpg)

## Features

- Local-first: el historial del portapapeles se guarda en una base de datos SQLite local en el dispositivo actual.
- Acceso rápido: abre el panel con <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd>, o personaliza el atajo en la configuración.
- Varios tipos de contenido: texto, enlaces, colores, fragmentos HTML, imágenes y entradas de archivos del portapapeles.
- Búsqueda y flujo de teclado: optimizado para consulta rápida, selección y pegado con Enter.
- Categorías guardadas: conserva fragmentos reutilizables para código, comandos, direcciones, plantillas de respuesta, prompts y más.
- Visor de imágenes: previsualiza, amplía, rota, copia de nuevo al portapapeles y extrae texto con OCR.
- Copia acumulativa: combina temporalmente varias copias de texto en un solo fragmento mientras recopilas material.
- Sincronización entre dispositivos: empareja dos dispositivos a través de internet intercambiando un ticket de invitación de un solo uso; el contenido del portapapeles viaja directo y cifrado de extremo a extremo (QUIC + perforación NAT, con un relé que reenvía solo texto cifrado si la perforación falla), sin cuenta en la nube; admite gestión multidispositivo, revocación y reconexión automática.
- Preferencias configurables: periodo de retención, diseño del panel, comportamiento de apertura predeterminado, atajo global, idioma y modo OCR.
- Sincronización autohospedada opcional: sincroniza solo categorías guardadas y contenido guardado de tipo texto; el historial bruto del portapapeles permanece local.
- iPaste comprueba la firma y la versión de las actualizaciones de GitHub Releases o Cloudflare R2.

## Download

Descarga la compilación más reciente desde [Releases](https://github.com/huangsheng6668/iPaste/releases/latest).

Destinos de la versión actual:

| Platform | Architecture | Notes |
| --- | --- | --- |
| Windows | x64 | Rust + GPUI (NSIS) |
| macOS | Apple Silicon | El pegado automático requiere permiso de Accesibilidad. |
| macOS | Intel | El pegado automático requiere permiso de Accesibilidad. |

### Permisos de macOS

En macOS, habilita Accesibilidad para iPaste y reinicia la aplicación para permitir el pegado automático.

## Quick Start

1. Inicia iPaste. Permanece en la bandeja y empieza a escuchar el portapapeles.
2. Copia texto, enlaces, colores o imágenes como de costumbre.
3. Pulsa <kbd>Command</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> o <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>V</kbd> para abrir el panel.
4. Busca, selecciona un elemento y pulsa Enter para pegarlo de nuevo en la aplicación activa.
5. Guarda el contenido reutilizable a largo plazo en categorías y organízalo alrededor de tu flujo de trabajo.

El pegado automático en macOS requiere permiso de Accesibilidad. El OCR de imágenes en Windows requiere descargar los modelos de PaddleOCR desde Settings.

## Privacy And Data

iPaste es local-first de forma predeterminada.

- La sincronización en la nube propia excluye el historial automático. Los dispositivos emparejados pueden recibir entradas automáticamente.
- Los datos locales se guardan en una base de datos SQLite dentro del directorio de datos de la aplicación del sistema.
- La sincronización entre dispositivos transfiere contenido directamente entre tus propios dispositivos a través de internet. La confianza se establece con un ticket de invitación de un solo uso; el transporte está cifrado de extremo a extremo con QUIC TLS (perforación NAT; un relé reenvía solo texto cifrado si falla); no hace falta ninguna cuenta en la nube.
- Cuando la sincronización en la nube está activada, solo se sincronizan categorías y entradas guardadas de texto, enlaces, colores y HTML.
- Los fragmentos de imagen y archivo están actualmente excluidos de la carga de sincronización en la nube.
- La sincronización en la nube requiere tu propia dirección de API y clave de API.
- El updater verifica los artefactos de versión firmados antes de la instalación.

Si tu portapapeles suele contener contraseñas, claves, datos de clientes o contenido interno de la empresa, confirma las reglas de seguridad de tu equipo antes de usar cualquier gestor de portapapeles.

## Platform Support

| Platform | Status | Notes |
| --- | --- | --- |
| macOS | Supported | En macOS, habilita Accesibilidad para iPaste y reinicia la aplicación para permitir el pegado automático. |
| Windows | Supported | OCR usa modelos descargables de PaddleOCR. |
| Linux | Not supported yet | Por el momento no hay versión oficial ni validación completa. |

## Development

iPaste usa Rust, GPUI y SQLite. La vista previa usa datos de ejemplo aislados. Sin opciones de vista previa se abre tu perfil habitual.

[Rust 1.95.0](.github/workflows/ci.yml) · Windows (MSVC, SDK, LLVM) · macOS (Xcode Command Line Tools)

```bash
cargo run --locked -p ipaste-gpui --bin ipaste-gpui -- --preview --seed-demo
cargo build --locked --release -p ipaste-gpui --bin ipaste-gpui
```

[GPUI](apps/ipaste-gpui/) · [Manga-OCR](apps/mocr-engine/) · [Rust crates](crates/) · [README (English)](README.md#development)

## How It Works

### Clipboard Capture

Rust guarda las entradas en SQLite y actualiza el panel de GPUI. El contenido de texto se deduplica y las imágenes se guardan en el directorio de datos local.

### Applying Snippets

Al pegar desde iPaste, la app escribe el fragmento seleccionado de nuevo en el portapapeles del sistema y luego dispara el atajo de pegado de la plataforma. El pegado directo en macOS requiere permiso de Accesibilidad.

### Saved Categories

Los elementos del historial y los elementos de categorías guardadas son conceptos distintos. Los elementos del historial caducan según la política de retención. Los elementos de categorías guardadas son capturas explícitas que se mantienen hasta que las elimines.

### Cloud Sync

La app de escritorio puede conectarse a una iPaste sync API autohospedada usando una dirección de API y una clave de API en Preferences. El alcance de la sincronización incluye categorías y elementos de categoría guardados de tipo texto. El código fuente del servicio de sincronización se publicará como open source cuando esté listo.

### Sincronización entre dispositivos

Dos instancias de iPaste se emparejan intercambiando un ticket de invitación de un solo uso: un dispositivo crea la invitación, el otro se une con el ticket y ambos confirman antes de cualquier transferencia. Los dispositivos se conectan directamente por internet mediante QUIC (perforación NAT; un relé reenvía solo texto cifrado si falla), y los clips y las categorías completas fluyen entre dispositivos emparejados; una categoría que no exista en el receptor se crea automáticamente. Los dispositivos emparejados pueden gestionarse o revocarse en cualquier momento, y las conexiones se reconectan automáticamente tras un corte. También se admite la sincronización automática al capturar: los clips de tipo texto se envían automáticamente, las imágenes y los archivos se envían manualmente, y puede ajustarse por dispositivo o desactivarse de forma global.

### Image OCR

En Windows puedes usar PaddleOCR o servicios compatibles con OpenAI. Vision, Manga-OCR y las acciones rápidas anteriores aún no están disponibles en GPUI.

## Contributing

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
npm ci
npm run lint
npm run test:scripts
```

Mantén el proyecto local-first, consciente de la privacidad y cuidadoso con cualquier cambio que sincronice datos de usuario. Para funciones grandes, abre primero un Issue para discutir límites y diseño de interacción.

## License

Este proyecto está licenciado bajo Apache License 2.0. Consulta [LICENSE](LICENSE) y [NOTICE](NOTICE).

Al redistribuir, conserva la licencia, el copyright y la información de NOTICE; los archivos modificados deben documentar sus cambios.
