### A `bone` component makes a skeleton of entities (#1625)
**Package.** rig
**What changed.** The rig package has a `bone` component (`name`, which defaults to the entity's own name). The `bone` entities under a root form a skeleton (`flint_rig::bones::BoneRig`), and a rig's composed pose, with its layers, is kept as `Skeleton::posed` and can be written back onto the bones. The rig-2d package's cutout characters are built on this. glTF skins work as before, and every skinned golden is unchanged.
**What to do.** Nothing.
