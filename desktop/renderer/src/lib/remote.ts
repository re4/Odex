/** The ssh host this window's engine runs on, or null for the local engine. */
export const REMOTE_HOST: string | null = new URLSearchParams(location.search).get('remote')

/** Whether this window works on another machine: paths and commands are that machine's. */
export const isRemote = REMOTE_HOST !== null
