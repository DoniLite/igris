---
type: added
---
`igris task spawn --model PROFILE` (also `model` in `igris_task_spawn` and the task API) runs a task with a model profile from the workspace. The node that runs it passes the model string mapped to its harness with that harness's model flag, and refuses a profile it does not offer, listing the ones it does. Owner-defined executors take profiles with `model_flag` in `[executors.<name>]`, and task lists show each task's profile.
