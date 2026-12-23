import type { Components } from "react-markdown";

export const previewMarkdownComponents: Components = {
  // Answers can quote untrusted text. A link must not be clickable (it could carry that text
  // away, or navigate the preview), and its destination must be readable.
  a({ node, href, children }) {
    const child = node?.children.length === 1 ? node.children[0] : undefined;
    const label = child?.type === "text" ? child.value : "";
    // Footnote anchors point inside the answer.
    if (!href || href.startsWith("#")) return <span>{children}</span>;
    const isSame = [label, encodeURI(label), `mailto:${label}`, `http://${label}`].includes(href);
    return isSame ? <span>{children}</span> : <span>{children} ({href})</span>;
  },
  table({ node, ...props }) {
    void node;
    return (
      <div className="preview-markdown-table-wrap">
        <table {...props} />
      </div>
    );
  },
};
