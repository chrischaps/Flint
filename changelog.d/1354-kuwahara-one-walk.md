### Kuwahara costs less than half what it did (#1354)
**Package.** engine
**What changed.** The `kuwahara` style walks its window once a pixel instead of once for each of its eight sectors: each sample goes straight into its own sector's sums. It draws the same picture byte for byte (every Kuwahara golden, Vulkan and DX12), at about a third of the GPU time (RTX 4070, `tavern_hub` at 1920x1080, p50: Vulkan 5.28 to 1.84 ms, DX12 5.40 to 1.53 ms). `radius` is still capped at 32.
**What to do.** Nothing. A look that left Kuwahara out for its cost can afford it now.
