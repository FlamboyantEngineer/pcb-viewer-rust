# contact-viewer

A small assembly, made in code so that every contact has a known size, with the list of its
contacts, gaps and overlaps. [The specification](../../specs/CONTACTS.md) says what the classes mean.

![A picked pair: a standoff under the board and the ring in which they touch](../../docs/images/contact-area.png)

```sh
python3 scripts/clean-build.py run --locked -p contact-viewer
```

- Click a row to see both bodies and what lies between them; click twice, or **Focus**, to go there.
- Click a body in the scene to list only its pairs; click beside it to list all again. While a pair is picked,
  clicks go through the faded bodies.
- Move the connector: only its own pairs are computed again. At -0.4 mm it stops cutting into the wall.
- The lid is not drawn at first. It is checked all the same.
- The cover is a sheet and the antenna has no model: the panel names both.

`--capture DIR` saves pictures of the main cases and closes the window. Without a display:

```sh
LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s "-screen 0 1400x900x24" \
    python3 scripts/clean-build.py run --locked -p contact-viewer -- --capture /tmp/contacts
```

For the web, with what [the field viewer](../field-viewer/README.md#web-page) needs:

```sh
python3 examples/field-viewer/build-web.py --example contact-viewer /tmp/contact-viewer-web
```

`src/viewer.rs` is what a host does: it keeps an `Assembly`, moves bodies in it, checks for a part of each
frame, and hands the report to `ContactPanel` and the picked pair to `PairLook`.
