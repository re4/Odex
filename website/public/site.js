const select = selector => document.querySelector(selector)
const reduced = matchMedia('(prefers-reduced-motion: reduce)')

function choose(button) {
  for (const sibling of button.parentElement.querySelectorAll('button')) {
    sibling.setAttribute('aria-pressed', sibling === button)
  }
}

function reveal(element) {
  if (!reduced.matches) {
    element.animate([{ opacity: .4, transform: 'translateY(5px)' }, { opacity: 1, transform: 'none' }],
      { duration: 260, easing: 'ease-out' })
  }
}

// Mobile navigation.
const menu = select('.menu')
const links = select('#links')
function setMenu(open) {
  links.classList.toggle('open', open)
  menu.setAttribute('aria-expanded', open)
}
menu.addEventListener('click', () => setMenu(!links.classList.contains('open')))
document.addEventListener('click', event => {
  if (!menu.contains(event.target)) setMenu(false)
})
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && links.classList.contains('open')) {
    setMenu(false)
    menu.focus()
  }
})
document.addEventListener('focusin', event => {
  if (!event.target.closest('.header')) setMenu(false)
})

// These screenshots come from the same Starfall project as the video.
const screenImage = select('.screen')
const steps = [
  {
    file: 'plan', title: 'Plan the fix',
    caption: 'Check the proposed changes and tests before the first edit. Adjust the plan or approve it.',
    alt: 'A three-step plan to restore player progress, with options to approve, edit or dismiss the plan.'
  },
  {
    file: 'goal', title: 'Set a persistent goal',
    caption: 'Give the team an hour and 100,000 tokens to restore the player’s last checkpoint.',
    alt: 'The Starfall goal editor in Odex. Persistent mode is on and three workers share the budget.'
  },
  {
    file: 'swarm', title: 'Follow the team',
    caption: 'Open the Swarm board to see the assignments, inspect reports or visit a worker’s chat.',
    alt: 'The Explorer, Verifier and Reviewer have finished their assignments in the Swarm board.'
  },
  {
    file: 'review', title: 'Review the patch',
    caption: select('#caption').textContent, alt: screenImage.alt
  }
]

let selected = Number(select('[data-view][aria-pressed="true"]').dataset.view)
for (const button of document.querySelectorAll('[data-view]')) {
  button.addEventListener('click', () => {
    const index = Number(button.dataset.view)
    if (index === selected) return
    selected = index
    choose(button)
    const step = steps[index]
    screenImage.src = 'images/' + step.file + '.png'
    screenImage.alt = step.alt
    select('#caption').textContent = step.caption
    reveal(screenImage)
  })
}

// The first stop is a short caption recording. The others are stills from the same session.
function odiveTour() {
  const buttons = [...document.querySelectorAll('.odive-steps button')]
  const panels = buttons.map(button => document.getElementById(button.getAttribute('aria-controls')))
  const voice = panels[0]
  const play = select('.odive-play')
  const progress = select('.odive-tour progress')
  const secondsPerStep = progress.max / panels.length
  let current = 0, frame, started

  function show(index) {
    if (index === current) return
    voice.pause()
    panels[current].hidden = true
    current = index
    choose(buttons[index])
    panels[index].hidden = false
    reveal(panels[index])
  }

  function pause() {
    cancelAnimationFrame(frame)
    frame = undefined
    voice.pause()
    play.querySelector('use').setAttribute('href', '#play')
    play.querySelector('span').textContent = progress.value === progress.max ? 'Replay tour' : 'Play tour'
  }

  function tick(now) {
    progress.value = (now - started) / 1000
    show(Math.min(panels.length - 1, Math.floor(progress.value / secondsPerStep)))
    if (progress.value === progress.max) pause()
    else frame = requestAnimationFrame(tick)
  }

  play.addEventListener('click', () => {
    if (frame !== undefined) return pause()
    if (progress.value === progress.max) {
      progress.value = 0
      show(0)
    }
    if (current === 0 && (!progress.value || !voice.ended)) {
      if (!progress.value) voice.currentTime = 0
      // Keep the poster and continue the tour if the browser cannot play the clip.
      voice.play().catch(() => {})
    }
    play.querySelector('use').setAttribute('href', '#pause')
    play.querySelector('span').textContent = 'Pause tour'
    started = performance.now() - progress.value * 1000
    frame = requestAnimationFrame(tick)
  })

  buttons.forEach((button, index) => button.addEventListener('click', () => {
    progress.value = index * secondsPerStep
    pause()
    show(index)
    if (index === 0) voice.load()
  }))
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) pause()
  })
}
odiveTour()

const goalScreen = select('#goal-screen')
const goalSetup = goalScreen.alt
for (const button of document.querySelectorAll('[data-goal]')) {
  button.addEventListener('click', () => {
    if (button.getAttribute('aria-pressed') === 'true') return
    choose(button)
    goalScreen.src = 'images/' + button.dataset.goal + '.png'
    goalScreen.alt = button.dataset.goal === 'editor' ? goalSetup
      : 'The paused goal records that the spawn logic is updated and the next task is to test both paths.'
    reveal(goalScreen)
  })
}

const tour = select('#tour')
const shot = select('#shot')
let current
function showStep(index) {
  current = (index + steps.length) % steps.length
  const step = steps[current]
  shot.src = 'images/' + step.file + '.png'
  shot.alt = step.alt
  select('#full').href = shot.src
  select('#tour-title').textContent = step.title
  select('#tour-copy').textContent = step.caption
  select('#counter').textContent = (current + 1) + ' / ' + steps.length
}
function openTour(index) {
  showStep(index)
  tour.showModal()
}
select('.window').addEventListener('click', () => openTour(selected))
for (const button of document.querySelectorAll('[data-shot]')) {
  button.addEventListener('click', () => openTour(Number(button.dataset.shot)))
}
select('#prev').addEventListener('click', () => showStep(current - 1))
select('#next').addEventListener('click', () => showStep(current + 1))
tour.addEventListener('keydown', event => {
  if (event.key === 'ArrowLeft') showStep(current - 1)
  if (event.key === 'ArrowRight') showStep(current + 1)
})

// Leave playback, seeking, fullscreen and caption selection to the native player.
const walkthrough = select('#walkthrough')
const movie = walkthrough.querySelector('video')
const chapters = [...walkthrough.querySelectorAll('[data-time]')]
for (const dialog of [tour, walkthrough]) {
  dialog.querySelector('.tour-bar button').addEventListener('click', () => dialog.close())
  dialog.addEventListener('click', event => {
    if (event.target === dialog) dialog.close()
  })
}
function activeChapter(button) {
  for (const chapter of chapters) {
    if (chapter === button) chapter.setAttribute('aria-current', 'true')
    else chapter.removeAttribute('aria-current')
  }
}
// Pages dev and some static hosts return the whole MP4 for a range request.
// Use that response as a seekable media source. Range-capable hosts can stream.
async function prepareMovie() {
  if (location.protocol === 'file:') return
  const source = movie.querySelector('source')
  try {
    const probe = await fetch(source.src, { headers: { Range: 'bytes=0-0' } })
    if (probe.status === 200) movie.src = URL.createObjectURL(await probe.blob())
  } catch {
    // The native source and direct download still work if the probe fails.
  }
}
let movieReady, startAt = 0
async function playChapter(chapter) {
  activeChapter(chapter)
  startAt = Number(chapter.dataset.time)
  if (!movieReady) {
    walkthrough.setAttribute('aria-busy', 'true')
    movieReady = prepareMovie().finally(() => walkthrough.removeAttribute('aria-busy'))
  }
  await movieReady
  if (!walkthrough.open || document.hidden) return
  if (movie.readyState) movie.currentTime = startAt
  movie.play().catch(error => {
    if (error.name === 'NotSupportedError') select('.movie-status').hidden = false
  })
}
movie.addEventListener('loadedmetadata', () => { movie.currentTime = startAt })
movie.addEventListener('timeupdate', () => {
  const match = chapters.findLast(chapter => movie.currentTime >= Number(chapter.dataset.time))
  if (match && !match.hasAttribute('aria-current')) activeChapter(match)
})
for (const target of [movie, movie.querySelector('source')]) {
  target.addEventListener('error', () => { select('.movie-status').hidden = false })
}
for (const link of document.querySelectorAll('[data-movie]')) {
  link.addEventListener('click', event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
    event.preventDefault()
    if (!movie.poster) movie.poster = 'images/home.png'
    walkthrough.showModal()
    playChapter(chapters[Number(link.dataset.movie)])
  })
}
for (const chapter of chapters) {
  chapter.addEventListener('click', () => playChapter(chapter))
}
walkthrough.addEventListener('close', () => movie.pause())
document.addEventListener('visibilitychange', () => {
  if (document.hidden && walkthrough.open) movie.pause()
})

// Worker report selection.
for (const button of document.querySelectorAll('[data-report]')) {
  button.addEventListener('click', () => {
    choose(button)
    select('.report strong').textContent = button.textContent.trim() + ' report'
    select('.report p').textContent = button.dataset.report
    reveal(select('.report'))
  })
}

// Commands match docs/vllm-setup.md. Keep the default command usable without JS.
const code = select('#command')
const copy = select('#copy')
const qwen = Array.from(code.childNodes, node => node.cloneNode(true))
const models = {
  gpt: ['openai/gpt-oss-20b', '--enable-auto-tool-choice', '--tool-call-parser openai', '--reasoning-parser openai_gptoss'],
  devstral: ['mistralai/Devstral-Small-2507', '--tokenizer-mode mistral', '--config-format mistral', '--load-format mistral', '--enable-auto-tool-choice', '--tool-call-parser mistral']
}
let feedback
function copied(message = 'Copy') {
  clearTimeout(feedback)
  copy.querySelector('span').textContent = message
  copy.querySelector('use').setAttribute('href', message === 'Copied' ? '#done' : '#copy-icon')
  if (message !== 'Copy') feedback = setTimeout(() => copied(), 2400)
}

for (const button of document.querySelectorAll('[data-model]')) {
  button.addEventListener('click', () => {
    choose(button)
    copied()
    if (button.dataset.model === 'qwen') {
      code.replaceChildren(...qwen)
    } else {
      const [name, ...flags] = models[button.dataset.model]
      const binary = document.createElement('b')
      binary.textContent = 'vllm serve'
      const model = document.createElement('em')
      model.textContent = name
      const args = ['', ...flags, '--max-model-len 131072', '--enable-prefix-caching']
      code.replaceChildren(binary, ' ', model, args.join(' \\\n  '))
    }
    reveal(code.parentElement)
  })
}
copy.addEventListener('click', async () => {
  try {
    await navigator.clipboard.writeText(code.textContent)
    copied('Copied')
  } catch {
    const range = document.createRange()
    range.selectNodeContents(code)
    const selection = getSelection()
    selection.removeAllRanges()
    selection.addRange(range)
    copied('Text selected')
  }
})

// A seeded sky stays still on resize. Only brightness and a few drifting particles move.
function starfield(canvas) {
  const ctx = canvas.getContext('2d')
  if (!ctx) return
  let width, height, points, request, visible = true, previous = 0

  function resize() {
    width = canvas.clientWidth
    height = canvas.clientHeight
    const dpr = Math.min(2, window.devicePixelRatio)
    canvas.width = width * dpr
    canvas.height = height * dpr
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0)

    let seed = 231
    const random = () => (seed = seed * 16807 % 2147483647) / 2147483647
    points = Array.from({ length: Math.ceil(width * height / 1550) }, () => ({
      x: random() * width, y: random() * height,
      phase: random() * 6.28, radius: .32 + random() ** 4 * 1.05,
      alpha: .26 + random() * .64
    }))
    draw(0)
  }

  function draw(t) {
    ctx.clearRect(0, 0, width, height)
    ctx.fillStyle = '#c6d8ff'
    for (const star of points) {
      const x = star.x + Math.sin(t * .23 + star.phase) * 2.6
      const y = star.y
      const glow = .75 + Math.sin(t * 1.3 + star.phase) * .25
      ctx.globalAlpha = glow * star.alpha * (Math.abs(x / width - .5) < .27 ? .48 : 1)
      if (star.radius > 1.18) {
        ctx.shadowColor = '#7498ff'
        ctx.shadowBlur = 8
      }
      ctx.beginPath()
      ctx.arc(x, y, star.radius, 0, 2 * Math.PI)
      ctx.fill()
      ctx.shadowBlur = 0
    }

    // Hand-placed four-point glints match the ones in the desktop's Orbit mark.
    for (const [x, y, size] of [[.105,.33,4], [.242,.152,3], [.805,.23,4.5], [.934,.414,2.8], [.176,.457,3.2], [.692,.096,2.7]]) {
      ctx.save()
      ctx.globalAlpha = .66 + .3 * Math.sin(t * 1.6 + x * 17)
      ctx.translate(width * x, height * y)
      ctx.scale(size, size)
      ctx.shadowColor = '#839aff'
      ctx.shadowBlur = 8
      ctx.beginPath()
      ctx.moveTo(0,-1.32)
      ctx.quadraticCurveTo(.08,-.1,1,0)
      ctx.quadraticCurveTo(.08,.1,0,1.32)
      ctx.quadraticCurveTo(-.08,.1,-1,0)
      ctx.quadraticCurveTo(-.08,-.1,0,-1.32)
      ctx.fill()
      ctx.restore()
    }

    for (const [x, y, shift] of [[.26, .17, 1.1], [.94, .25, 5.9]]) {
      const p = ((t + shift) % 10) / 2.4
      if (p > 1) continue
      ctx.save()
      ctx.translate(width * x - p * 210, height * y + p * 92)
      ctx.rotate(-.413)
      ctx.globalAlpha = .58 * Math.sin(p * Math.PI)
      const tail = ctx.createLinearGradient(0, 0, 134, 0)
      tail.addColorStop(0, '#dee7ff')
      tail.addColorStop(.18, '#a5b5ff9c')
      tail.addColorStop(1, '#8997ff00')
      ctx.fillStyle = tail
      ctx.fillRect(0, 0, 134, .85)
      ctx.restore()
    }
    ctx.globalAlpha = 1
  }

  function animate(now) {
    if (now - previous >= 1000 / 30) {
      draw(now / 1000)
      previous = now
    }
    request = requestAnimationFrame(animate)
  }

  function update() {
    cancelAnimationFrame(request)
    if (!visible || document.hidden) return
    if (reduced.matches) draw(0)
    else request = requestAnimationFrame(animate)
  }

  new ResizeObserver(resize).observe(canvas)
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting
    update()
  }).observe(canvas)
  reduced.addEventListener('change', update)
  document.addEventListener('visibilitychange', update)
}
starfield(select('#stars'))
