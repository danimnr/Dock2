# Dock2

![Dock2](assets/dock2_banner.png)

Un dock para Windows 11 que ocupa el lugar de la barra de tareas. Compañero de [Glid2](https://github.com/danimnr/Glid2). Primera versión, todavía en desarrollo.

## Qué hace

- Apps ancladas y abiertas, con aumento al pasar el ratón, nombre y punto de "abierta".
- Clic: abrir, traer al frente o minimizar; con varias ventanas, pasa de una a otra.
- Clic central: abrir otra ventana. Clic derecho: mantener o quitar del Dock, cerrar, salir.
- Respuesta al pulsar: el icono se hunde un poco y, al soltar, da un pequeño bote.
- Botones de Inicio, ajustes rápidos y notificaciones.
- Clic derecho: "Iniciar con Windows" (marca de verificación), sin tocar nada más del registro.
- Botón rojo de seguridad: cierra Dock2 y devuelve la barra de Windows.
- Flota sobre el escritorio sin reservar espacio. Si la ventana activa lo pisaría, se esconde; vuelve al llevar el ratón al borde inferior.
- Desaparece cuando algo ocupa la pantalla completa.
- La primera vez copia las apps ancladas en tu barra de tareas.

## Usar

```sh
cargo run --release
```

- **Salir:** Ctrl + Alt + Q, o clic derecho sobre el dock. La barra de tareas vuelve.
- **Si la barra no vuelve:** `Dock2.exe --restore`.
- **Probar sin ocultar la barra:** `Dock2.exe --keep-taskbar`.

## Seguridad y estabilidad

- Un segundo proceso restaura la barra si Dock2 se cierra de cualquier forma.
- No necesita permisos de administrador ni se conecta a la red.
- Guarda solo `%APPDATA%\Dock2\pins.txt` y, mientras la barra está oculta, `taskbar.state`.

## Pendiente

- **Efecto lámpara** al minimizar y restaurar. Hay una versión a medias en la rama `lampara`: funciona, pero restaurar tarda alrededor de un segundo y las franjas pueden desfasarse.

## Limitaciones actuales

- Solo el monitor principal.
- No muestra los iconos de la bandeja (junto al reloj) ni el reloj: falta la barra superior.
- No hay miniaturas de ventanas, ajustes ni reordenación arrastrando.
- El desenfoque del fondo usa una función de Windows no documentada; si desaparece, el dock se ve más opaco.
- Las ventanas de apps abiertas como administrador no se pueden controlar sin elevar el dock.

## Licencia

[MIT](LICENSE).
