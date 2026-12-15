### A scene with many copies of one model loads without reading its file once a copy (#2383)
**Package.** engine
**What changed.** A scene's load read a model's GLB again for every entity naming it, to see whether it expands into nodes, and forgot the answer when it didn't. Now each file is read once a load however many entities name it, so a terrain scattering tens of thousands of `model.asset` copies (SkiMountain's 81,487 trees and rocks) no longer spends seconds re-reading two small files. A reload still reads each file once, in case it changed.
**What to do.** Nothing.
