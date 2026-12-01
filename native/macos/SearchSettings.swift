import SwiftUI

struct SearchSettings: View {
    @ObservedObject var model: SearchModel
    @State private var pageSizeText: String
    @State private var invalidPageSize = false

    init(model: SearchModel) {
        self.model = model
        _pageSizeText = State(initialValue: String(model.pageSize))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Search inside Photos libraries", isOn: Binding(
                get: { model.searchInsidePhotosLibraries },
                set: model.setSearchInsidePhotosLibraries
            ))
            .toggleStyle(.checkbox)

            Text("The library itself stays searchable. Searching its contents may trigger a macOS permission request.")
                .foregroundStyle(.secondary)

            Divider().padding(.vertical, 4)

            Toggle("Pause after a page of results", isOn: Binding(
                get: { model.limitResults },
                set: model.setLimitResults
            ))
            .toggleStyle(.checkbox)

            HStack {
                Text("Results per page")
                TextField("Results per page", text: $pageSizeText)
                    .textFieldStyle(.roundedBorder)
                    .labelsHidden()
                    .multilineTextAlignment(.trailing)
                    .frame(width: 110)
                    .onSubmit(applyPageSize)
                Button("Apply", action: applyPageSize)
            }
            .disabled(!model.limitResults)

            if invalidPageSize && model.limitResults {
                Text("Enter a whole number from 1 to 4,294,967,295.")
                    .foregroundStyle(.secondary)
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func applyPageSize() {
        guard model.limitResults else { return }
        let text = pageSizeText.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.utf8.allSatisfy({ (48...57).contains($0) }), let size = UInt32(text), size > 0 {
            model.setPageSize(size)
            invalidPageSize = false
        } else {
            invalidPageSize = true
        }
        pageSizeText = String(model.pageSize)
    }
}
