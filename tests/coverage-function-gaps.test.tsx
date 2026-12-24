import { afterEach, describe, expect, it } from 'bun:test'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { AttachmentPickerButton } from '@/features/attachments/attachment-picker'
import {
  createPreviewRecoveryController,
  type PreviewArtifactDoc,
  type PreviewArtifactSummary,
  type PreviewClock,
} from '@/features/artifact/preview-recovery'

afterEach(() => {
  cleanup()
})

describe('coverage function gaps', () => {
  it('opens the hidden file input when the attachment picker button is clicked', () => {
    const { container } = render(<AttachmentPickerButton onFilesSelected={() => {}} />)
    const input = container.querySelector('input[type="file"]') as HTMLInputElement
    let clicks = 0
    input.addEventListener('click', () => {
      clicks += 1
    })
    fireEvent.click(screen.getByRole('button', { name: '添加附件' }))
    expect(clicks).toBe(1)
  })

  it('uses the default version label and ignores list refresh failures on artifact selection', async () => {
    const clock: PreviewClock = {
      now: () => 0,
      setTimeout: () => 1,
      clearTimeout: () => {},
    }
    let listCalls = 0
    let failRead = false
    const list: PreviewArtifactSummary[] = [{ id: 'art1', title: '作品', type: 'html' }]
    const controller = createPreviewRecoveryController({
      clock,
      listArtifacts: async () => {
        listCalls += 1
        if (listCalls > 1) throw new Error('list refresh failed')
        return list
      },
      readArtifact: async (artifactId, versionId): Promise<PreviewArtifactDoc> => {
        if (failRead) throw new Error('版本不存在')
        return {
          conversationId: 'conv-1',
          id: artifactId,
          title: '作品',
          type: 'html',
          versionId: versionId ?? 'v3',
          versionNumber: versionId === 'v1' ? 1 : 3,
          content: `<p>${versionId ?? 'v3'}</p>`,
        }
      },
      registerHtml: async (_html, identity) => ({
        id: `reg-${identity.attempt}`,
        url: `about:blank#${identity.attempt}`,
      }),
      releaseHtml: () => {},
      sanitizeSvg: (content) => ({ safe: true, srcDoc: content }),
    })

    await controller.openConversation('conv-1')
    const displayedAttempt = controller.getSnapshot().displayedAttempt
    expect(displayedAttempt).not.toBeNull()
    controller.notifyIframeLoad(displayedAttempt!)

    failRead = true
    await controller.selectVersion('v1')
    expect(controller.getSnapshot().errorMessage).toBe('v1 读取失败：版本不存在')

    failRead = false
    await expect(controller.selectArtifact('art1')).resolves.toBeUndefined()
    expect(listCalls).toBe(2)
  })
})
