# Words in a picture (yggdrasil-words)

What "Text from the screen" (`packages/lock`, `yggdrasil-shot --text`) and the Picture Viewer (`packages/pictures`) read text with:
[Tesseract](https://github.com/tesseract-ocr/tesseract), which is not on every installation ("Text recognition" in Agora).

- `ready()`: the languages to read with (the desktop's own, English, then the others that are installed), or None without Tesseract.
- `prepared` and `read`: the text of a part of a screen.
- `find`: every word of any picture with its place. A photo is read best at about 3 million pixels, a screenshot at up to three times its
  size, and nothing tells beforehand which of the two a picture is: it is read both ways at once, and what has more sure letters is kept.

The picture goes to Tesseract through a pipe and never becomes a file. Tesseract runs in a box (bubblewrap) that has the system's
programs to read, no network, no home, nothing to write to, and limits for memory and time: a picture can come from anyone.
