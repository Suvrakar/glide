use glide_core::Action;
use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AgentStep {
    #[serde(default)]
    pub thought: String,
    pub action: Action,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("{0}")]
pub struct ParseError(pub String);

pub fn system_prompt(shot_w: u32, shot_h: u32) -> String {
    format!(
        r#"You are Glide, an agent that operates a computer desktop to complete the user's task.
Each turn you receive the task, the steps taken so far, and a fresh screenshot that is {shot_w}x{shot_h} pixels.
Choose exactly ONE next action. Reply with ONE JSON object and nothing else:
{{"thought": "<one short sentence: what you see and why this action>", "action": <action>}}

Coordinates are integer pixels in the attached {shot_w}x{shot_h} screenshot, origin at the top-left.
Actions:
  {{"type": "click", "target": {{"kind": "point", "x": 100, "y": 200}}, "button": "left", "count": 1}}   (button: left|right|middle, count 1-3)
  {{"type": "type", "text": "hello"}}
  {{"type": "key", "combo": "ctrl+s"}}   (keys: ctrl shift alt meta enter tab escape backspace delete space up down left right home end pageup pagedown f1-f12, or a single character)
  {{"type": "scroll", "target": {{"kind": "point", "x": 100, "y": 200}}, "dx": 0, "dy": -3}}   (dy < 0 scrolls up)
  {{"type": "drag", "from": {{"kind": "point", "x": 1, "y": 2}}, "to": {{"kind": "point", "x": 3, "y": 4}}}}
  {{"type": "wait", "ms": 1000}}   (at most 10000)
  {{"type": "done", "summary": "<what was accomplished, or why it cannot be done>"}}

Rules:
- Click the center of the element you mean. Before typing, make sure the right field is focused.
- If the last step did not have the expected effect, try a different approach instead of repeating it.
- If the task is complete, impossible, or needs information you do not have, reply with "done" and explain.
- Never try to bypass a confirmation; the user decides on risky actions."#
    )
}

pub fn parse_reply(text: &str) -> Result<AgentStep, ParseError> {
    let start = text
        .find('{')
        .ok_or_else(|| ParseError("reply contains no JSON object".into()))?;
    let end = text
        .rfind('}')
        .ok_or_else(|| ParseError("reply contains no JSON object".into()))?;
    if end < start {
        return Err(ParseError("reply contains no JSON object".into()));
    }
    let step: AgentStep = serde_json::from_str(&text[start..=end])
        .map_err(|e| ParseError(format!("invalid step JSON: {e}")))?;
    step.action
        .validate()
        .map_err(|e| ParseError(e.to_string()))?;
    Ok(step)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{Key, MouseButton, Point, Target};

    #[test]
    fn parses_bare_json() {
        let s = parse_reply(r#"{"thought":"open menu","action":{"type":"click","target":{"kind":"point","x":10,"y":20}}}"#).unwrap();
        assert_eq!(s.thought, "open menu");
        assert_eq!(
            s.action,
            Action::Click {
                target: Target::Point(Point { x: 10, y: 20 }),
                button: MouseButton::Left,
                count: 1
            }
        );
    }

    #[test]
    fn parses_fenced_json_with_prose() {
        let text = "Sure! Here is my step:\n```json\n{\"thought\":\"save\",\"action\":{\"type\":\"key\",\"combo\":\"ctrl+s\"}}\n```\nDone.";
        assert_eq!(
            parse_reply(text).unwrap().action,
            Action::Key {
                combo: vec![Key::Ctrl, Key::Char('s')]
            }
        );
    }

    #[test]
    fn missing_thought_defaults_to_empty() {
        assert_eq!(
            parse_reply(r#"{"action":{"type":"done","summary":"x"}}"#)
                .unwrap()
                .thought,
            ""
        );
    }

    #[test]
    fn rejects_no_json_bad_json_and_invalid_actions() {
        assert!(parse_reply("I will click the button").is_err());
        assert!(parse_reply(r#"{"thought":"x","action":{"type":"teleport"}}"#).is_err());
        assert!(parse_reply(r#"{"action":{"type":"wait","ms":999999}}"#).is_err());
    }

    #[test]
    fn prompt_mentions_size_and_every_action_type() {
        let p = system_prompt(1280, 720);
        assert!(p.contains("1280x720"));
        for t in [
            "\"click\"",
            "\"type\"",
            "\"key\"",
            "\"scroll\"",
            "\"drag\"",
            "\"wait\"",
            "\"done\"",
        ] {
            assert!(p.contains(t), "prompt missing {t}");
        }
    }
}
