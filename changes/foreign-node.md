---
type: security
---
Another person's node now sees only the tasks it launched on your node, and its tasks get none of your node's secrets unless you allow them per project with `igris node grant PEER --secrets --project IDS`. A task request names the project's remote, and a project id that is another repository on the receiving node is refused. The audit log records whether each request came from one of your machines or a foreign node.
