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

// The gallery and the guided demo share the same real desktop captures.
const steps = [
  {
    file: 'home', focus: '59% 54%', title: 'Start with the bug',
    copy: 'The bookshop offers free shipping from $50. A customer with exactly $50 in the cart still pays $5.',
    alt: 'The bookshop project open in Odex with a prompt to fix the shipping cutoff.'
  },
  {
    file: 'plan', focus: '39% 40%', title: 'Check the plan',
    copy: 'The tests cover $49.99 and $50.01. Odex proposes a test for exactly $50 before changing the comparison.',
    alt: 'A proposed plan to fix free shipping at exactly $50 with Approve and run, Edit plan, and Dismiss controls.',
    caption: 'Look over the proposed files and tests. Edit the plan or approve it before Odex changes anything.'
  },
  {
    file: 'review', focus: '79% 53%', title: 'Review the patch',
    copy: 'One character fixes the cutoff. The new test checks that a subtotal of 5,000 cents ships for free.',
    alt: select('.screen').alt,
    caption: select('#caption').textContent
  },
  {
    file: 'swarm', focus: '39% 52%', title: 'Follow up with Swarm',
    copy: 'A $5 coupon drops the order below $50. Three workers trace the code, cart, and tests. Shipping cancels out the discount.',
    alt: 'Odex shows the reports from three workers alongside the total with and without the coupon.',
    caption: 'Follow each worker in a separate thread. The lead collects the findings in your chat. Preview in 0.2.7.'
  }
]

let selected = 2
const screenImage = select('.screen')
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

const tour = select('#tour')
const shot = select('#shot')
const playback = select('#playback')
const timeline = select('.timeline div')
const duration = 6200
let current, elapsed, lastTime, frame, playing, zoom

function play(active) {
  cancelAnimationFrame(frame)
  playing = active
  playback.setAttribute('aria-label', active ? 'Pause demo' : 'Play demo')
  playback.querySelector('use').setAttribute('href', active ? '#pause' : '#play')
  if (active) {
    lastTime = performance.now()
    zoom?.play()
    frame = requestAnimationFrame(tick)
  } else {
    zoom?.pause()
  }
}

function tick(time) {
  elapsed += Math.max(0, time - lastTime)
  lastTime = time
  if (elapsed >= duration) {
    if (current < steps.length - 1) {
      showStep(current + 1, true)
    } else {
      timeline.style.transform = 'scaleX(1)'
      play(false)
    }
    return
  }
  timeline.style.transform = 'scaleX(' + ((current + elapsed / duration) / steps.length) + ')'
  frame = requestAnimationFrame(tick)
}

function showStep(index, autoplay) {
  current = (index + steps.length) % steps.length
  elapsed = 0
  const step = steps[current]
  zoom?.cancel()
  shot.src = 'images/' + step.file + '.png'
  shot.alt = step.alt
  select('#full').href = shot.src
  select('#tour-title').textContent = step.title
  select('#tour-copy').textContent = step.copy
  select('#counter').textContent = (current + 1) + ' / ' + steps.length
  timeline.style.transform = 'scaleX(' + (current / steps.length) + ')'

  if (!reduced.matches) {
    shot.style.transformOrigin = step.focus
    const scale = matchMedia('(max-width: 610px)').matches ? 2.05 : 1.22
    zoom = shot.animate([
      { transform: 'none', offset: 0 },
      { transform: 'none', offset: .07 },
      { transform: 'scale(' + scale + ')', offset: .7 },
      { transform: 'scale(' + scale + ')' }
    ], { duration, easing: 'ease-in-out', fill: 'forwards' })
  } else {
    zoom = null
  }
  play(autoplay)
}

function openTour(index, autoplay) {
  tour.showModal()
  showStep(index, autoplay && !reduced.matches)
  // Wait until a visitor opens the tour before loading the remaining screens.
  for (const step of steps) {
    const img = new Image()
    img.src = 'images/' + step.file + '.png'
  }
}
for (const button of document.querySelectorAll('[data-tour]')) {
  button.addEventListener('click', () => openTour(Number(button.dataset.tour), true))
}
select('.window').addEventListener('click', () => openTour(selected, false))
select('#dismiss').addEventListener('click', () => tour.close())
select('#prev').addEventListener('click', () => showStep(current - 1, playing))
select('#next').addEventListener('click', () => showStep(current + 1, playing))
playback.addEventListener('click', () => {
  if (elapsed >= duration) showStep(0, true)
  else play(!playing)
})
tour.addEventListener('keydown', event => {
  if (event.key === 'ArrowLeft') showStep(current - 1, playing)
  if (event.key === 'ArrowRight') showStep(current + 1, playing)
})
tour.addEventListener('click', event => {
  if (event.target === tour) tour.close()
})
tour.addEventListener('close', () => {
  play(false)
  zoom?.cancel()
})
document.addEventListener('visibilitychange', () => {
  if (document.hidden && tour.open) play(false)
})
reduced.addEventListener('change', () => {
  if (tour.open) showStep(current, false)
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
