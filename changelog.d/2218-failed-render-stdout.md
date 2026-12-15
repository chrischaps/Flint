### A `flint render` that fails says only its error (#2218)
**Package.** engine
**What changed.** A render that fails (a schema folder that isn't there, a scene that won't load) no longer prints `Pipeline builds: 0.0 ms` on stdout after it: the error on stderr is all it says. A render that succeeds prints the line as before.
**What to do.** Nothing.
