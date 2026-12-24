// English is written in the scripts. A page in another language carries the
// phrases it needs, tools/pages.py puts them into #phrases. A list is a plural,
// its first value selects the form: tr(['{n} step', '{n} steps'], { n }).
const tr = (() => {
  const phrases = JSON.parse(document.getElementById('phrases').textContent)
  const plural = new Intl.PluralRules(document.documentElement.lang)
  const FORMS = ['one', 'few']

  return (phrase, values = {}) => {
    const count = Object.values(values)[0]
    const key = Array.isArray(phrase) ? phrase.at(-1) : phrase
    let text = phrases[key] ?? key

    if (Array.isArray(phrase)) {
      const form = plural.select(count)
      if (Array.isArray(text)) text = text[FORMS.indexOf(form)] ?? text.at(-1)
      else if (form === 'one') text = phrase[0]
    }
    return text.replace(/\{(\w+)\}/g, (_, name) => values[name])
  }
})()
