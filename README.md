# HomePVAdmin

Aplicación de **consola** (TUI) para monitorizar y, opcionalmente, limitar la
exportación a red de un inversor **Huawei SUN2000** mediante **Modbus TCP**.
No hay interfaz web, ni servidor HTTP, ni Electron: todo ocurre en la terminal.

El objetivo es tener una herramienta local, auditable y segura. La aplicación
arranca **en modo solo lectura**; escribir en el inversor es una acción
deliberada, avisada y verificada.

```
┌ HomePVAdmin 0.1.0 ───────────────────── SOLO LECTURA ─┐
│ ● ONLINE   SUN2000-5KTL-L1 · SN HV…   actualizado 17:24 │
├─────────────────────────────────────────────────────────┤
│ Potencia PV │ Potencia AC │ Potencia de red            │
│   4.50 kW   │   4.40 kW   │ importando 0.10 kW         │
│ …                                                       │
└─────────────────────────────────────────────────────────┘
```

## Estado

Versión inicial centrada en:

- Monitorización en tiempo real: potencia PV/AC, pico de potencia del día,
  strings y seguidores MPP, red, temperatura, eficiencia, alarmas y energía
  diaria/mensual/anual/total.
- Lectura opcional del medidor Huawei DTSU666-H: la aplicación consulta y
  decodifica el bloque `37100–37137`, incluyendo potencia neta (con el sentido
  importación/exportación), valores por fase y energías importada y exportada.
  Los datos aparecen en la pantalla Panel y en `homepvadmin read`; si el bloque no
  está disponible, el resto de la monitorización continúa.
- Control del **límite de exportación** por vatios, porcentaje, exportación
  cero o sin límite.
- Registro de telemetría en SQLite, auditoría de escrituras (JSONL) y log
  diario.
- Servidor Modbus simulado para probar todo sin hardware.

Fuera de alcance por ahora: baterías, arranque/parada del inversor, configuración
de red del equipo y soporte Modbus RTU (la capa existe, pero el transporte
implementado es TCP).

## Requisitos

- Rust estable (edición 2024, `rust-version = 1.85`).
- Inversor Huawei SUN2000 con Modbus TCP habilitado (normalmente a través de un
  **SDongle** o del AP WiFi del inversor).
- Un único cliente Modbus conectado a la vez. Si Home Assistant, EVCC u otro
  programa está leyendo el inversor, desconéctalo antes.

## Compilar

```sh
cargo build --release
```

El binario queda en `target/release/homepvadmin`.

## Probar sin hardware

El proyecto incluye un inversor simulado con el mapa de registros habitual y
login de instalador:

```sh
# Terminal 1
cargo run -- mock --port 15020 --unit 1

# Terminal 2
export INVERSOR_PASSWORD=00000a
cargo run -- --host 127.0.0.1 --port 15020 --unit 1 read
cargo run -- --host 127.0.0.1 --port 15020 --unit 1 tui
```

El mock usa usuario `installer`, contraseña `00000a`, modelo
`SUN2000-5KTL-L1`, P_MAX 5000 W. También simula el medidor DTSU666-H
(`37100–37137`) con potencias por fase y energías importada/exportada, para
poder probar la pantalla Histórico sin hardware. Las escrituras a los registros
`474xx` solo se aceptan tras el login, igual que en el equipo real.

## Configuración

La configuración local está en `config.toml` y no se sube al repositorio.
En una copia nueva, créala desde la plantilla segura con:

```sh
cargo run -- config init
```

Al compilar, Cargo copia `config.toml` al directorio de salida; si aún no
existe, usa `config.example.toml`. Si editas `config.toml`, vuelve a compilar
para que los cambios se apliquen.

```sh
cargo run -- config show # muestra la configuración cargada
cargo run -- config path # imprime la ruta de la copia cargada
```

Ejemplo mínimo:

```toml
[connection]
host = "192.168.1.100"
port = 502          # 6607 en algunos firmwares
unit_id = 1         # 0 con el inversor (Local O&M / AP WiFi)
framing = "mbap"    # usa "rtu" solo si el equipo envía tramas RTU con CRC
timeout_ms = 15000

[control]
read_only = true    # true = nunca se escribe
max_power_margin = 0.98

[installer]
username = "installer"
password_env = "INVERSOR_PASSWORD"
```

La contraseña **no** se guarda en el TOML por defecto: se lee de la variable de
entorno indicada en `installer.password_env` (`INVERSOR_PASSWORD`). También
puedes pasarla por entorno al arrancar:

```sh
INVERSOR_PASSWORD='00000a' homepvadmin tui
```

`framing` indica cómo se enmarcan las PDUs sobre TCP: `mbap` es Modbus TCP
estándar y `rtu` usa tramas RTU con CRC. Aunque `6607` suele usar RTU sobre TCP
en algunos equipos, otros usan MBAP; el puerto no basta para decidir. `probe`
prueba ambos framings.

`config.example.toml` contiene una plantilla de referencia. También puedes
indicar otra configuración explícitamente con `--config RUTA`.

## Uso

```sh
homepvadmin probe                  # prueba puerto, unit id y framing; muestra identidad
homepvadmin read                   # lectura legible
homepvadmin read --json            # lectura completa en JSON
homepvadmin read --raw             # vuelca registros en crudo
homepvadmin control status         # estado del límite de exportación
homepvadmin control export-limit --watts 3000 --dry-run
homepvadmin control export-limit --watts 3000
homepvadmin control export-limit --percent 55.5
homepvadmin control export-limit --zero       # exige escribir ENVIAR
homepvadmin control export-limit --unlimited  # exige escribir ENVIAR
homepvadmin tui                    # interfaz de terminal
homepvadmin tui --write            # arranca con escritura armada (sigue pidiendo confirmación)
```

Opciones globales: `--config RUTA`, `--host`, `--port`, `--unit`,
`--framing mbap|rtu`, `-v`/`-vv`.

### Si `probe` no encuentra el inversor

`probe` prueba los puertos `502`/`6607`, los unit ids `1`, `0`, `100` y `2`, y
los framings `mbap`/`rtu`. Para `6607` prueba primero RTU y para `502` primero
MBAP. Al terminar muestra un diagnóstico de puertos:

- `6607` abierto: es el puerto de los firmwares nuevos (inversor con IP propia,
  **Local O&M**) y también puede ser la gestión del dongle. Habitualmente usa
  **RTU sobre TCP**, aunque no es universal: prueba ambos framings con
  `homepvadmin probe` o verifica qué trama usa un cliente que ya funciona.
- `502` abierto: es el puerto del SDongle o de firmwares antiguos, normalmente
  **MBAP**; prueba `--unit 1` (inversor tras el dongle) o `100` (el propio
  dongle).
- Si el puerto acepta TCP pero no responde a Modbus, lo más probable es que
  **otro cliente** ocupe el único canal (cliente comercial, Home Assistant,
  EVCC, la app FusionSolar…). Ciérralo por completo antes de reintentar.

### TUI

| Tecla        | Acción                                             |
| ------------ | -------------------------------------------------- |
| `1`–`6`      | Cambiar de pantalla                                |
| `Tab` / `←` `→` | Cambiar de pantalla (fuera de Histórico)        |
| `F5`         | Forzar una lectura                                 |
| `F2`         | Activar/desactivar el modo escritura               |
| `?`          | Ayuda                                              |
| `q`, `Ctrl+C`| Salir                                              |

En la pantalla de **Control**:

| Tecla | Acción                                                    |
| ----- | --------------------------------------------------------- |
| `w`   | Límite por potencia (vatios)                              |
| `p`   | Límite por porcentaje                                     |
| `z`   | Exportación cero (requiere escribir `ENVIAR`)             |
| `u`   | Sin límite (requiere escribir `ENVIAR`)                   |

Pantallas: Panel, PV/AC, Histórico, Control, Diagnóstico y Ayuda.

La pantalla **Panel** (`1`) muestra la potencia instantánea intercambiada con
la red, el **consumo de la vivienda** y, en el panel Energía, las energías
acumuladas importada y exportada leídas del medidor.

El consumo de la casa no es un registro del inversor: se calcula con el balance
`producción AC − potencia neta de red` (positiva al exportar, negativa al
importar). Sin medidor DTSU666-H solo se puede estimar a partir de la producción
AC, y la tarjeta lo indica como «estimado sin medidor».

La pantalla **Histórico** (`3`) dibuja el día completo seleccionado (00:00–24:00)
con la **producción AC**, el **consumo de la vivienda** y la **exportación a la
red**. Al abrir la pantalla muestra hoy; `←` y `→` recorren días anteriores y
permiten volver hasta hoy. Los días se cargan desde `telemetry.db`. Cuando la
línea de consumo cruza por encima de la de producción, la diferencia se está
importando de la red; cuando queda por debajo, el excedente es lo exportado. El
consumo se calcula con el balance entre la producción AC y la potencia neta del
medidor; sin medidor, solo se puede estimar a partir de la producción.

## Modelo de seguridad

La escritura es la parte sensible, así que está protegida en varias capas:

1. **`control.read_only = true` por defecto.** Bloquea cualquier escritura,
   incluso desde la CLI.
2. **Modo escritura explícito en la TUI.** Aunque `read_only = false`, hay que
   armar la escritura con `F2`; el encabezado muestra `SOLO LECTURA`,
   `ESCRITURA DESACTIVADA` o `MODO ESCRITURA`.
3. **Aviso previo obligatorio.** Antes de enviar, se muestra un modal con
   modelo, número de serie, valor actual, valor nuevo, efecto real y los
   registros exactos que se van a escribir.
4. **Foco inicial en Cancelar.** `Esc` cancela siempre. No hay envío con una
   sola tecla.
5. **Confirmación reforzada.** Exportación cero y sin límite exigen teclear
   `ENVIAR` en mayúsculas.
6. **Validación contra P_MAX.** Los vatios se limitan a
   `P_MAX × max_power_margin` (0,98 por defecto).
7. **Lectura de verificación.** Tras escribir se releen los registros y se
   compara lo leído con lo solicitado.
8. **Rollback.** Si la verificación falla, se intenta restaurar el estado
   anterior.
9. **Sin reintentos ciegos.** Un timeout no se reintenta automáticamente.
10. **Auditoría.** Cada intento se registra en `audit.jsonl` con valores antes y
    después.

Secuencias de escritura usadas:

| Comando           | Registros                                                        |
| ----------------- | ---------------------------------------------------------------- |
| Límite en vatios  | `47416 = W` (I32, 2 registros), después `47415 = 6`               |
| Límite en %       | `47418 = % × 10` (I16), después `47415 = 7`                       |
| Exportación cero  | `47415 = 5`, `47416 = 0`, `47418 = 0`                             |
| Sin límite        | `47415 = 0`, `47416 = 0`, `47418 = 0`                             |

Registros alternativos de derating (`40125`, `40126`) están documentados pero
**no se usan** hasta confirmarlos en el equipo real.

## Datos y logs

Directorio por defecto: el mismo directorio que el binario. Puedes cambiarlo
con `logging.dir`.

- `telemetry.db`: muestras periódicas del estado del inversor (tabla `samples`,
  SQLite en modo WAL).
- `audit.jsonl`: un registro por cada intento de escritura, con resultado,
  valores antes/después y error si lo hubo.
- `homepvadmin.log.YYYY-MM-DD`: log de la aplicación (más detalle con `-v`/`-vv`).

## Probado contra el mock

```sh
cargo test
```

Cubre códec de registros, decodificación, login (incluida firma incorrecta),
validación de comandos, flujo de confirmación de la TUI (foco en Cancelar,
`ENVIAR`, límites por P_MAX, `read_only`) y un ciclo completo de escritura y
lectura de verificación contra el mock: vatios, porcentaje, cero y sin límite.

## Limitaciones conocidas

- Solo Modbus **TCP**.
- Sin batería, sin arranque/parada, sin configuración del equipo.
- El mapa de registros puede variar según modelo y firmware. `homepvadmin probe`
  y `homepvadmin read --raw` ayudan a confirmarlo.
- La lectura del medidor está cubierta por pruebas contra el mock, pero aún no
  se ha podido validar la respuesta de un medidor real; ver `docs/setup.md`.

## Licencia

MIT.
