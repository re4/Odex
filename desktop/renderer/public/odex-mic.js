/* global AudioWorkletProcessor, registerProcessor */
// Send one 50 ms block at a time. The AudioContext resamples the input to 16 kHz.
// The node's output stays silent so the microphone is never played back.
class OdexMicrophone extends AudioWorkletProcessor {
  constructor() {
    super()
    this.pcm = new Int16Array(800)
    this.used = 0
  }

  process(inputs) {
    const channel = inputs[0]?.[0]
    if (!channel) return true
    for (const sample of channel) {
      this.pcm[this.used++] = Math.round(Math.max(-1, Math.min(1, sample)) * 32767)
      if (this.used === this.pcm.length) {
        this.port.postMessage(this.pcm, [this.pcm.buffer])
        this.pcm = new Int16Array(800)
        this.used = 0
      }
    }
    return true
  }
}
registerProcessor('odex-microphone', OdexMicrophone)
