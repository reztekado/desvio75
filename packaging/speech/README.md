# Networks of the speech meter

The program Desvio75 needs the file `speech.safetensors` for its speech meter. Keep this folder beside the program file, with
the name `speech`. All other functions operate without it.

The file has two trained networks from other projects:

| Part | Source | Licence |
|---|---|---|
| `phones` | Acoustic model of [vosk-model-small-en-us-0.15](https://alphacephei.com/vosk/models), Copyright 2020 Alpha Cephei Inc. | [Apache-2.0](LICENSE-Apache-2.0) |
| `detector` | [Silero VAD](https://github.com/snakers4/silero-vad), Copyright 2020-present Silero Team | [MIT](LICENSE-MIT) |

**Changes:** `convert.py` removes the parts that the program does not use, combines some layers, and stores the numbers with
16 bits. The results of the networks do not change by more than 0.003.

To make the file again, use the commands at the start of `convert.py`.

The speech in the tests of `crates/mpx-meter` is from the data set [FLEURS](https://huggingface.co/datasets/google/fleurs)
of Google (Brazilian Portuguese), with the licence CC BY 4.0. It is a part of one sentence, with a different level.
