"""Check status without submitting a task or printing any task text."""

from skydive_for_all import Skydive, SkydiveError


def main() -> None:
    try:
        state = Skydive().status()["state"]
    except SkydiveError as error:
        raise SystemExit(str(error)) from None
    if isinstance(state.get("active"), bool):
        print("Task active." if state["active"] else "No active task.")
    else:
        print("App reachable; task state unknown.")


if __name__ == "__main__":
    main()
