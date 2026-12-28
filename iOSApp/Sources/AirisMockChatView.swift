import SwiftUI

struct AirisMockChatView: View {
    var isWorking = false

    var body: some View {
        ScrollView(showsIndicators: false) {
            VStack(alignment: .leading, spacing: 16) {
                AirisMockBubble("어젯밤 백업 잘 됐는지 확인해 줘")
                AirisMockToolGroup(isExpanded: !isWorking)
                answer
                if isWorking {
                    AirisMockBubble("사진 백업에서 하나 복원 시험도 해 줘")
                    liveActivity
                    AirisMockBubble("끝나면 시험 폴더도 지워 줘", isQueued: true)
                }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 16)
        }
        .defaultScrollAnchor(isWorking ? .bottom : .top)
        .background(AirisStyle.background.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) { AirisMockComposer(isWorking: isWorking) }
        .airisMockNavigation("백업 상태 점검") {
            Image(systemName: "ellipsis")
        }
    }

    private var liveActivity: some View {
        VStack(alignment: .leading, spacing: 12) {
            AirisMockToolRow(icon: "terminal", verb: "명령 실행", target: "ls -t photos/")
            AirisMockToolRow(icon: "doc.text", verb: "파일 읽음", target: "manifest.json")
            Text("최근 백업에서 사진 한 장을 골라 시험 폴더에 복원하겠습니다.")
                .font(.callout)
                .lineSpacing(4)
            AirisMockToolRow(icon: "terminal", verb: "명령 실행 중", target: "restore.sh --test", isRunning: true)
            HStack(spacing: 6) {
                AirisMockDot(engine: .claude)
                Text("작업 중 · 42초").monospacedDigit()
            }
            .font(.caption)
            .foregroundStyle(AirisStyle.secondary)
        }
        .foregroundStyle(AirisStyle.primary)
    }

    private var answer: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("백업 3건 모두 성공했습니다.")
                .lineSpacing(4)
            Text("백업 결과")
                .font(.title3.weight(.semibold))
                .padding(.top, 4)
            table
            Text("직접 확인하려면 아래 명령을 쓰세요.")
                .lineSpacing(4)
            code
            Text("Claude · Sonnet 5.6 · medium · 23k · 17초")
                .font(.caption2)
                .monospacedDigit()
                .foregroundStyle(AirisStyle.muted)
        }
        .font(.callout)
        .foregroundStyle(AirisStyle.primary)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var table: some View {
        VStack(spacing: 0) {
            row("대상", "완료", "크기", header: true)
            row("문서", "02:04", "4.2GB")
            row("사진", "02:31", "61GB")
            row("데이터베이스", "03:00", "820MB", last: true)
        }
        .padding(.horizontal, 12)
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(AirisStyle.separator, lineWidth: 0.5))
    }

    private func row(_ name: String, _ time: String, _ size: String, header: Bool = false, last: Bool = false) -> some View {
        HStack {
            Text(name).frame(maxWidth: .infinity, alignment: .leading)
            Text(time).frame(width: 64, alignment: .trailing)
                .fontDesign(header ? .default : .monospaced)
            Text(size).frame(width: 74, alignment: .trailing)
                .fontDesign(header ? .default : .monospaced)
        }
        .font(header ? .caption : .footnote)
        .foregroundStyle(header ? AirisStyle.secondary : AirisStyle.primary)
        .padding(.vertical, 8)
        .overlay(alignment: .bottom) { if !last { AirisMockHairline() } }
    }

    private var code: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("bash").fontDesign(.monospaced)
                Spacer()
                Image(systemName: "doc.on.doc")
                Text("복사")
            }
            .font(.caption2)
            .foregroundStyle(AirisStyle.secondary)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            AirisMockHairline()
            Text("tail -n 3 /var/log/backup.log\ndu -sh /srv/backup/*")
                .font(.system(.footnote, design: .monospaced))
                .lineSpacing(3)
                .padding(12)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(AirisStyle.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

private struct AirisMockBubble: View {
    let text: String
    let isQueued: Bool

    init(_ text: String, isQueued: Bool = false) {
        self.text = text
        self.isQueued = isQueued
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            Text(text)
                .font(.callout)
                .foregroundStyle(AirisStyle.primary)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(Color.white.opacity(0.13), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            if isQueued {
                Label("대기 중", systemImage: "clock")
                    .font(.caption2)
                    .foregroundStyle(AirisStyle.primary)
            }
        }
        .opacity(isQueued ? 0.45 : 1)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.leading, 40)
    }
}

private struct AirisMockToolRow: View {
    let icon: String
    let verb: String
    let target: String
    var isRunning = false

    var body: some View {
        HStack(spacing: 8) {
            Group {
                if isRunning {
                    ProgressView().controlSize(.mini)
                } else {
                    Image(systemName: icon)
                }
            }
            .frame(width: 18)
            Text(verb).foregroundStyle(isRunning ? AirisStyle.primary : AirisStyle.secondary)
            Text(target)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(AirisStyle.muted)
                .lineLimit(1)
            Image(systemName: "chevron.right")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(AirisStyle.muted)
            Spacer(minLength: 0)
        }
        .font(.footnote)
        .foregroundStyle(AirisStyle.secondary)
        .frame(height: 18)
    }
}

private struct AirisMockToolGroup: View {
    let isExpanded: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "square.stack").frame(width: 18)
                Text("작업 3개 실행")
                Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                    .font(.system(size: 9, weight: .semibold))
            }
            .font(.footnote)
            .foregroundStyle(AirisStyle.secondary)
            if isExpanded {
                VStack(alignment: .leading, spacing: 10) {
                    AirisMockToolRow(icon: "terminal", verb: "명령 실행", target: "tail backup.log")
                    AirisMockToolRow(icon: "doc.text", verb: "파일 읽음", target: "backup.sh")
                    AirisMockToolRow(icon: "pencil", verb: "파일 수정", target: "report.md")
                }
                .padding(.leading, 12)
                .overlay(alignment: .leading) {
                    Rectangle().fill(AirisStyle.separator).frame(width: 1)
                }
                .padding(.leading, 8)
            }
        }
    }
}

private struct AirisMockComposer: View {
    let isWorking: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(isWorking ? "덧붙일 말" : "Airis에게 메시지")
                .font(.callout)
                .foregroundStyle(AirisStyle.muted)
                .padding(.horizontal, 4)
                .padding(.top, 2)
            HStack(spacing: 8) {
                Image(systemName: "plus")
                    .font(.system(size: 15, weight: .semibold))
                    .frame(width: 32, height: 32)
                    .overlay(Circle().stroke(AirisStyle.separator, lineWidth: 1))
                HStack(spacing: 7) {
                    AirisMockDot(engine: .claude)
                    Text("Claude · Sonnet 5.6 · medium").lineLimit(1)
                    Image(systemName: "chevron.up.chevron.down").font(.system(size: 9))
                }
                .font(.system(.caption2, design: .monospaced))
                .padding(.horizontal, 10)
                .frame(height: 32)
                .overlay(Capsule().stroke(AirisStyle.separator, lineWidth: 1))
                Spacer(minLength: 0)
                Image(systemName: isWorking ? "stop.fill" : "arrow.up")
                    .font(.system(size: isWorking ? 14 : 16, weight: .bold))
                    .foregroundStyle(.black)
                    .frame(width: 36, height: 36)
                    .background(AirisStyle.primary, in: Circle())
            }
        }
        .foregroundStyle(AirisStyle.primary)
        .padding(12)
        .background(AirisStyle.surface, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).stroke(AirisStyle.separator, lineWidth: 0.5))
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(AirisStyle.background)
    }
}

#Preview("대화") {
    NavigationStack { AirisMockChatView() }.preferredColorScheme(.dark)
}

#Preview("작업 중") {
    NavigationStack { AirisMockChatView(isWorking: true) }.preferredColorScheme(.dark)
}
