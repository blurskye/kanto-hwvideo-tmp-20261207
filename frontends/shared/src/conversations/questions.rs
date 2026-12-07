//! Answer drafts shared by graphical and terminal question cards. A typed answer, a
//! number and a checkbox ("yes" or "no") all live in `other`; choices use `selected`.
use kanto_contracts::runs::questions::{AskUser, Question, QuestionKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnswerDraft {
    pub selected: Vec<Vec<usize>>,
    pub other: Vec<String>,
}
impl AnswerDraft {
    pub fn new(questions: &[Question]) -> Self {
        Self {
            selected: vec![vec![]; questions.len()],
            other: questions
                .iter()
                .map(|q| match q.kind {
                    QuestionKind::Checkbox => "no".into(),
                    _ => String::new(),
                })
                .collect(),
        }
    }
    pub fn set_checked(&mut self, question: usize, checked: bool) {
        if let Some(value) = self.other.get_mut(question) {
            *value = if checked { "yes" } else { "no" }.into();
        }
    }
    pub fn is_checked(&self, question: usize) -> bool {
        self.other.get(question).is_some_and(|value| value == "yes")
    }
    pub fn choose(&mut self, questions: &[Question], question: usize, option: usize) {
        let Some(q) = questions.get(question) else {
            return;
        };
        if option >= q.options.len() {
            return;
        }
        self.other[question].clear();
        let selected = &mut self.selected[question];
        if !q.multi_select {
            selected.clear();
        }
        if let Some(index) = selected.iter().position(|&i| i == option) {
            selected.remove(index);
        } else {
            selected.push(option);
            selected.sort_unstable();
        }
    }
    pub fn answer(&self, index: usize, question: &Question) -> Result<Vec<String>, &'static str> {
        let typed = self.other[index].trim();
        let values = match question.kind {
            QuestionKind::Text | QuestionKind::Number => vec![typed.to_owned()],
            QuestionKind::Checkbox => vec![self.other[index].clone()],
            QuestionKind::Choice if question.allow_other && !typed.is_empty() => {
                vec![typed.to_owned()]
            }
            QuestionKind::Choice => self.selected[index]
                .iter()
                .filter_map(|&index| {
                    question
                        .options
                        .get(index)
                        .map(|option| option.label.clone())
                })
                .collect(),
        };
        AskUser {
            questions: vec![question.clone()],
        }
        .validate_answers(std::slice::from_ref(&values))?;
        Ok(values)
    }

    pub fn answers(&self, questions: &[Question]) -> Result<Vec<Vec<String>>, &'static str> {
        questions
            .iter()
            .enumerate()
            .map(|(index, question)| self.answer(index, question))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn form_draft_answers_text_number_checkbox_and_select() {
        let input: AskUser = serde_json::from_value(serde_json::json!({"questions":[
            {"question":"Name?","kind":"text"},
            {"question":"Age?","kind":"number"},
            {"question":"News?","kind":"checkbox"},
            {"question":"Plan?","options":[{"label":"Free"},{"label":"Pro"}],"allow_other":false}
        ]}))
        .unwrap();
        let q = &input.questions;
        let mut d = AnswerDraft::new(q);
        assert!(d.answers(q).is_err(), "text, number and plan are empty");
        d.other[0] = " Ada ".into();
        d.other[1] = "36".into();
        d.choose(q, 3, 1);
        // An unticked checkbox answers "no", and a typed answer cannot replace a select.
        d.other[3] = "Enterprise".into();
        assert_eq!(
            d.answers(q).unwrap(),
            vec![vec!["Ada"], vec!["36"], vec!["no"], vec!["Pro"]]
        );
        d.set_checked(2, true);
        assert!(d.is_checked(2));
        d.other[1] = "many".into();
        assert!(d.answers(q).is_err());
    }

    #[test]
    fn question_draft_single_multi_and_other_answers() {
        let input: AskUser = serde_json::from_value(serde_json::json!({"questions":[
            {"question":"Color?","options":[{"label":"Red"},{"label":"Blue"}]},
            {"question":"Toppings?","multi_select":true,"options":[{"label":"Olives"},{"label":"Cheese"}]}
        ]})).unwrap();
        let mut d = AnswerDraft::new(&input.questions);
        assert!(d.answers(&input.questions).is_err());
        d.choose(&input.questions, 0, 0);
        d.choose(&input.questions, 0, 1);
        d.choose(&input.questions, 1, 0);
        d.choose(&input.questions, 1, 1);
        assert_eq!(
            d.answers(&input.questions).unwrap(),
            vec![vec!["Blue"], vec!["Olives", "Cheese"]]
        );
        d.choose(&input.questions, 1, 0);
        d.other[0] = " Green ".into();
        assert_eq!(
            input.format_answers(&d.answers(&input.questions).unwrap()),
            "\"Color?\" = [\"Green\"]\n\"Toppings?\" = [\"Cheese\"]"
        );
    }
}
