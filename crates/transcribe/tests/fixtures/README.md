# Test audio

`ru-en.wav` — 18.5 s, 16 kHz mono, 16-bit: about 10 s of Russian, then about 8 s of English, without a pause long enough to split them into two VAD chunks. The transcriber has to notice the mixed chunk and transcribe each part in its own language. The app's e2e suite `transcribe` plays it into a null sink and records it.

Both parts are cut from LibriVox recordings, which are in the public domain:

- Pushkin, «Повести Белкина», chapter 1 («Выстрел»): «Какая-то таинственность окружала его судьбу…»;
- Doyle, «The Adventures of Sherlock Holmes», chapter 1 («A Scandal in Bohemia»): "I had seen little of Holmes lately…".
