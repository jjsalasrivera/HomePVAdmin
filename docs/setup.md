# Puesta en marcha con hardware real

Esta guía cubre la conexión a un Huawei SUN2000 por Modbus TCP (SDongle o AP
WiFi del inversor), la comprobación con `homepvadmin probe` y la habilitación
consciente de escrituras.

> La aplicación funciona en macOS y Linux. En una Raspberry Pi usa una versión
> de 64 bits y compila en la propia Pi o con compilación cruzada.

## 1. Preparar el inversor

1. Asegúrate de que el instalador ha habilitado **Modbus TCP** en FusionSolar.
   En muchos equipos se activa desde la app, en *Ajustes del dispositivo →
   Comunicación → Modbus TCP*.
2. Conecta el **SDongle** por Ethernet a tu red y asígnale una **IP fija** en el
   router (DHCP reservado). Anota la IP.
3. Comprueba que **ningún otro cliente** está usando Modbus a la vez. El SDongle
   admite un único cliente concurrente. Desactiva temporalmente integraciones
   como Home Assistant, EVCC, Node-RED, etc.
4. Si vas a usar el **AP WiFi del inversor**, conéctate a su red
   (`192.168.200.1`) y usa `unit_id = 0`.

Datos habituales:

| Parámetro | SDongle (LAN) | Inversor con IP propia (Local O&M) | AP WiFi del inversor |
| --------- | ------------- | ---------------------------------- | -------------------- |
| Host      | IP fija del SDongle (p. ej. `192.168.1.100`) | IP del inversor en tu LAN | `192.168.200.1` |
| Puerto    | `502` | `6607` (firmware nuevo) o `502` (antiguo) | `6607` (nuevo) o `502` (antiguo) |
| Framing   | `mbap` (Modbus TCP estándar) | depende del firmware; prueba `mbap` y `rtu` | depende del firmware; prueba ambos |
| Unit ID   | `1` (inversor tras el dongle); `100` (el propio dongle) | `0` o `1` | `0` |

El puerto `6607` con **Local O&M** puede usar RTU sobre TCP (unit id + PDU +
CRC) o Modbus TCP con cabecera MBAP, según el firmware. En el cliente comercial,
`TCP` indica el transporte; comprueba el framing en la captura o usa `probe`
para probar ambos. No elijas RTU solo por el puerto.

Si el inversor tiene IP propia en la red (WiFi/Ethernet integrados), el puerto
`6607` se abre al activar **Local O&M** en FusionSolar:
*Settings → Router connection settings → Local O&M* (cuenta de instalador).

## 2. Configurar la aplicación

```sh
cargo build --release
```

La configuración local `config.toml` está excluida del repositorio. Créala
desde la plantilla segura con `homepvadmin config init`; si todavía no existe,
Cargo usa `config.example.toml`. Al editar `config.toml`, vuelve a compilar para
que los cambios se apliquen:

```toml
[connection]
host = "192.168.1.100"
port = 502
unit_id = 1
framing = "mbap"       # usa el framing confirmado con probe/cliente comercial
timeout_ms = 15000
connect_timeout_ms = 5000

[polling]
fast_ms = 5000

[control]
read_only = true
max_power_margin = 0.98

[logging]
telemetry = true
audit = true

[installer]
username = "installer"
password_env = "INVERSOR_PASSWORD"
```

La contraseña de instalador (habitualmente `00000a` si no se cambió) se pasa por
entorno y no se escribe en disco:

```sh
export INVERSOR_PASSWORD='00000a'
```

## 3. Probar la conexión

```sh
homepvadmin probe
```

`probe` prueba el puerto, unit id y framing configurados y, si falla, las
combinaciones habituales (`502`/`6607`, unit `1`/`0`/`100`/`2`, framing
`mbap`/`rtu`). La primera combinación que responde muestra modelo, número de
serie, PN, firmware, P_MAX, estado del login, límite de exportación actual y la
configuración exacta que hay que usar.

El unit id `100` identifica al propio SDongle; `1` suele ser el inversor tras el
dongle; `0` el inversor con IP propia o su AP WiFi. Si nada responde, el propio
comando muestra un diagnóstico.

Interpretación del diagnóstico:

| Puerto 502 | Puerto 6607 | Significado |
| ---------- | ----------- | ----------- |
| cerrado | abierto | El equipo expone el puerto del firmware nuevo / Local O&M (o la gestión del dongle), pero no respondió a Modbus: prueba `--framing rtu` y `unit 0`, y cierra otros clientes. |
| abierto | — | Modbus acepta TCP pero no responde: probablemente **otro cliente** ocupa el único canal del inversor/dongle. |
| cerrado | cerrado | IP incorrecta, equipo apagado o Modbus/Local O&M deshabilitado. |

Si un cliente comercial ya funciona con `6607` y `unit 0`, usa esa misma
combinación en `inversor`. Si el cliente usa el modo **RTU** (tramas con CRC,
como Modbux), añade `--framing rtu`:

```sh
homepvadmin probe --host <IP> --port 6607 --unit 0 --framing rtu
```

El fallo más frecuente es que **el cliente comercial siga conectado**: el
inversor solo admite una conexión Modbus a la vez. Ciérralo por completo antes
de probar. Si el puerto `502` está cerrado y el `6607` abierto pero no responde,
revisa también que **Local O&M** (inversor con IP propia) o el **Modbus TCP sin
restricciones** (SDongle) estén activados en FusionSolar.

Si no responde nada:

- Confirma que Modbus TCP está activo en FusionSolar.
- Haz `ping` al equipo y revisa la IP.
- Prueba `--port 6607`.
- Prueba ambos framings (`--framing mbap` y `--framing rtu`), sobre todo en `6607`.
- Desconecta cualquier otro cliente Modbus.
- Aumenta `timeout_ms` (el inversor puede tardar).

Después:

```sh
homepvadmin read            # resumen legible
homepvadmin read --json     # estructura completa
homepvadmin read --raw      # registros en crudo, útil para verificar el mapa
```

Guarda la salida de `probe` y `read --raw` junto con modelo y firmware: es la
referencia para confirmar que los registros coinciden con los esperados.

## 4. Verificar el límite de exportación (solo lectura)

```sh
homepvadmin control status
```

Compara el modo y los valores con lo que muestra FusionSolar. La aplicación lee:

- `47415`: modo (`0` sin límite, `5` cero, `6` vatios, `7` porcentaje).
- `47416`: límite en vatios (I32, dos registros).
- `47418`: límite en porcentaje × 10 (I16).

Si el bloque no está disponible, la aplicación lo indica; no asume valores.

## 5. Primera escritura controlada

No actives escrituras hasta haber validado la lectura.

1. Cambia `control.read_only = false` en la configuración.
2. Prepara la escritura sin enviar nada:

   ```sh
   homepvadmin control export-limit --watts 3000 --dry-run
   ```

   Revisa modelo, serie, valor actual, valor nuevo, registros y efecto.

3. Haz un cambio pequeño y reversible, por ejemplo limitar a un valor alto y
   volver a “sin límite”, verificando cada paso:

   ```sh
   homepvadmin control export-limit --watts 4000
   homepvadmin control status
   homepvadmin control export-limit --unlimited
   homepvadmin control status
   ```

4. Revisa `audit.jsonl` junto al binario para confirmar los valores
   antes/después.

En la TUI, el flujo equivalente es: `4` (Control) → `F2` (armar escritura) →
`w`/`p`/`z`/`u` → revisar el modal → `→` para elegir *Enviar* → `Enter`.
Exportación cero y sin límite piden además escribir `ENVIAR`.

> Si el inversor no responde a la escritura, la aplicación relee y, si no
> coincide, intenta restaurar el estado anterior. Un timeout **no** se reintenta
> a ciegas: revisa el estado con `control status` antes de repetir.

## 6. Registro de datos

- `telemetry.db`: muestras de telemetría en la tabla SQLite `samples`
  (modo WAL). No se genera un archivo CSV.
- `audit.jsonl`: cada intento de escritura con registros y resultado.
- `homepvadmin.log.YYYY-MM-DD`: log de la aplicación.

Puedes cambiar el directorio con `logging.dir` (usa `"binary"` para guardarlos
junto al ejecutable). Para consultar o exportar telemetría a otro sistema,
accede a `telemetry.db` con una herramienta compatible con SQLite, por ejemplo
`sqlite3 telemetry.db 'SELECT * FROM samples ORDER BY ts_epoch'`. No hay
servidor HTTP a propósito.

Si hay un medidor Huawei DTSU666-H conectado y el firmware expone sus registros
`37100–37137`, la TUI muestra la potencia importada/exportada y las energías
acumuladas en ambos sentidos. Si el bloque no existe, la aplicación continúa
sin datos del medidor.

## 7. Raspberry Pi / ejecución continua

- Usa Raspberry Pi OS de 64 bits.
- Copia el binario compilado o compila en la Pi (`cargo build --release`).
- Exporta `INVERSOR_PASSWORD` en el servicio, no en el TOML.
- Ejecuta la TUI dentro de una sesión `tmux`/`screen` si quieres dejarla abierta,
  o programa lecturas puntuales con `homepvadmin read`.
- Evita lanzar dos instancias: comparten el único cliente Modbus del SDongle.

Ejemplo de unidad `systemd` para una lectura periódica (ajusta rutas):

```ini
[Unit]
Description=HomePVAdmin lectura
After=network-online.target

[Service]
Type=oneshot
Environment=INVERSOR_PASSWORD=00000a
ExecStart=/opt/homepvadmin/homepvadmin read --json

[Install]
WantedBy=multi-user.target
```

## 8. Antes de dar por validado el equipo

Anota y conserva:

- Modelo, PN, firmware y número de serie (`homepvadmin probe`).
- Puerto y unit id que funcionaron.
- Salida de `homepvadmin control status` antes y después de cada prueba.
- Confirmación visual en FusionSolar de que el límite cambió como se esperaba.
- Cualquier registro que difiera de lo documentado.

Con esos datos se puede ajustar el mapa de registros y cerrar la validación de
la Fase 0.
