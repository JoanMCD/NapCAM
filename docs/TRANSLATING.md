# Adding a language

NapCam reads language files from the folder `lang` next to `napcam.exe`. A file is plain UTF-8 text:

```
# name = Espanol
Uebersicht => Resumen
Aufnahme gestartet: {n} => Grabacion iniciada: {n}
```

* The text **before** ` => ` is the German source text (the key), the text after it is the translation.
* `{name}` placeholders must stay as they are; `\n` is a line break.
* Lines starting with `#` are comments; the first line `# name = ...` is the name shown in the language list.
* Texts without a translation are shown in German.

How to start: copy `lang/en.lang` to e.g. `lang/es.lang`, change the `# name =` line and translate the part after ` => `.
The language then shows up in Settings -> View -> Language. Cyrillic, Turkish, Polish, French, Spanish and other
Latin/Greek/Cyrillic scripts display with the built-in font (CJK and right-to-left scripts do not).

To contribute a language, open a pull request with the new `lang/xx.lang` file.
After code changes, `lang/en.lang` is the reference for which texts exist.
