"""Workshop flyer author and reviewer roles for the agents demo."""
from pathlib import Path
import sys
import time


def parse_brief(text):
    fields = {}
    for raw in text.splitlines():
        line = raw.strip()
        if not line or ":" not in line:
            continue
        key, _, value = line.partition(":")
        fields[key.strip().lower()] = value.strip()
    required = ("event", "studio", "day", "time", "seats", "price")
    missing = [k for k in required if not fields.get(k)]
    if missing:
        sys.exit(f"Missing workshop brief fields: {', '.join(missing)}")
    return fields


def check_draft(brief, draft_text):
    lines = [line.strip() for line in draft_text.splitlines() if line.strip()]
    issues = []
    if not lines or not lines[0].startswith("# ") or not lines[0][2:].strip():
        issues.append("missing non-empty Markdown headline")

    found = {}
    duplicates = set()
    for line in lines:
        if not line.startswith("- ") or ":" not in line:
            continue
        key, _, value = line[2:].partition(":")
        label = key.strip().lower()
        value = value.strip()
        if label in found:
            duplicates.add(label)
        found[label] = value

    for label, title in (
        ("studio", "Studio"),
        ("day", "Day"),
        ("time", "Time"),
        ("seats", "Seats"),
        ("price", "Price"),
    ):
        expected = brief[label]
        if label in duplicates:
            issues.append(f"duplicate {title} entry in flyer.md")
        elif label not in found:
            issues.append(f"missing {title} (expected {expected})")
        elif found[label] != expected:
            issues.append(f"{title} mismatch: expected {expected}, found {found[label]}")
    return issues


def run_author(request, resume_session, protocol):
    brief_path = request["inputs"]["brief"]
    brief_text = Path(brief_path).read_text(encoding="utf-8")
    brief = parse_brief(brief_text)

    if "answer" not in request:
        session = protocol.Session(f"demo-author-{request['runId']}-{request['jobId']}")
        session.init()
        session.text(
            "Local Claude simulator (offline): reading workshop.txt before "
            "drafting flyer.md. Autopilot handles calls, waits and decisions."
        )
        time.sleep(0.5)
        session.tool("call-read-workshop", "Read", {"file_path": "workshop.txt"}, brief_text)
        time.sleep(0.5)
        question = (
            f"Read workshop.txt ({brief['studio']}, {brief['day']}, {brief['time']}, "
            f"{brief['seats']} seats, {brief['price']}). "
            "What headline should open flyer.md? For example: Saturday in Clay"
        )
        session.blocked(question)
        return

    request_id = request.get("requestId")
    if not isinstance(request_id, str) or not request_id:
        sys.exit("Missing requestId on continuation turn")
    if not resume_session:
        sys.exit("Expected --resume session ID on continuation turn")

    session = protocol.Session(resume_session)
    raw_answer = request["answer"].rstrip("\r\n")
    headline = " ".join(part for part in raw_answer.splitlines() if part)
    if not headline.strip():
        session.init()
        session.blocked(
            "Headline cannot be empty. Enter a headline for flyer.md, "
            "for example: Saturday in Clay"
        )
        return

    flyer_text = (
        f"# {headline}\n\n"
        f"{brief['event']} at {brief['studio']}\n\n"
        f"- Studio: {brief['studio']}\n"
        f"- Day: {brief['day']}\n"
        f"- Time: {brief['time']}\n"
        f"- Seats: {brief['seats']}\n"
        f"- Price: {brief['price']}\n"
    )
    (Path(request["artifactDir"]) / "flyer.md").write_text(flyer_text, encoding="utf-8")

    session.init()
    session.text(
        f"Resumed session {resume_session} with owner answer ({request_id}). "
        "Writing flyer.md with the chosen headline and workshop facts."
    )
    time.sleep(0.5)
    session.tool("call-write-flyer", "Write", {"file_path": "flyer.md"}, flyer_text)
    time.sleep(0.5)
    session.completed(
        "Wrote flyer.md with the chosen headline and all workshop facts.",
        {"draft": "flyer.md"},
    )


def run_review(request, protocol):
    attempt = protocol.attempt_number(request["attemptId"])
    if attempt == 1:
        time.sleep(0.5)
        protocol.emit_http_error(429, "Simulated HTTP 429 rate limit before reading files.")

    brief_text = Path(request["inputs"]["brief"]).read_text(encoding="utf-8")
    draft_text = Path(request["inputs"]["subject"]).read_text(encoding="utf-8")
    brief = parse_brief(brief_text)

    session = protocol.Session(f"demo-review-{request['runId']}-{request['jobId']}")
    session.init()
    session.text(
        "Local Claude simulator (offline): reading workshop.txt and flyer.md "
        "to verify studio, schedule, seats and price."
    )
    time.sleep(0.5)
    session.tool("call-review-brief", "Read", {"file_path": "workshop.txt"}, brief_text)
    time.sleep(0.5)
    session.tool("call-review-draft", "Read", {"file_path": "flyer.md"}, draft_text)
    time.sleep(0.5)

    issues = check_draft(brief, draft_text)
    if not issues:
        accepted = True
        message = (
            f"Verified flyer.md against workshop.txt: {brief['studio']}, {brief['day']}, "
            f"{brief['time']}, {brief['seats']} seats, {brief['price']}."
        )
    else:
        accepted = False
        message = "Rejected flyer.md: " + "; ".join(issues) + "."

    session.completed(message, {"accepted": accepted})


def run(packet, resume_session, protocol):
    request = packet["request"]
    outputs = packet.get("outputs", {})
    if "draft" in outputs:
        run_author(request, resume_session, protocol)
    elif "accepted" in outputs:
        run_review(request, protocol)
    else:
        sys.exit(f"Unsupported demo agent outputs: {sorted(outputs)}")
